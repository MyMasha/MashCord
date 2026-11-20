use crate::{Error, ExtensionKind, Invocation, MAX_IO_BYTES, MAX_MODULE_BYTES, Output, Package};
use wasmi::{
	Config, EnforcedLimits, Engine, ExternType, FuncType, Instance, Linker, Module, Store,
	StoreLimits, StoreLimitsBuilder, TrapCode, ValType,
};

const MEMORY_BYTES: usize = 16 * 1024 * 1024;
const FUEL: u64 = 10_000_000;
const MAX_CACHED_MODULES: usize = crate::MAX_PLUGINS;
const MAX_CACHED_MODULE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
struct ModuleCache {
	entries: std::collections::VecDeque<(Box<[u8]>, Engine, Module)>,
	bytes: usize,
}

impl ModuleCache {
	fn get(&mut self, wasm: &[u8]) -> Option<(Engine, Module)> {
		let index = self
			.entries
			.iter()
			.position(|(cached, _, _)| cached.as_ref() == wasm)?;
		let entry = self.entries.remove(index)?;
		let result = (entry.1.clone(), entry.2.clone());
		self.entries.push_back(entry);
		Some(result)
	}

	fn insert(&mut self, wasm: &[u8], engine: Engine, module: Module) {
		if wasm.len() > MAX_CACHED_MODULE_BYTES {
			return;
		}
		if self.get(wasm).is_some() {
			return;
		}
		while self.entries.len() >= MAX_CACHED_MODULES
			|| self.bytes + wasm.len() > MAX_CACHED_MODULE_BYTES
		{
			let Some((evicted, _, _)) = self.entries.pop_front() else {
				break;
			};
			self.bytes = self.bytes.saturating_sub(evicted.len());
		}
		self.bytes += wasm.len();
		self.entries.push_back((wasm.into(), engine, module));
	}
}

std::thread_local! {
	static MODULE_CACHE: std::cell::RefCell<ModuleCache> = std::cell::RefCell::new(ModuleCache::default());
}

fn engine() -> Engine {
	let mut config = Config::default();
	config
		.consume_fuel(true)
		.allow_start_fn(false)
		.ignore_custom_sections(true)
		.set_max_recursion_depth(128)
		.set_min_stack_height(4096)
		.set_max_stack_height(256 * 1024)
		.set_max_cached_stacks(0)
		.enforced_limits(EnforcedLimits::strict());
	Engine::new(&config)
}

fn module(engine: &Engine, bytes: &[u8]) -> Result<Module, Error> {
	if bytes.len() > MAX_MODULE_BYTES {
		return Err(Error::Limit);
	}
	let module = Module::new(engine, bytes).map_err(|_| Error::Module)?;
	if module.imports().next().is_some() {
		return Err(Error::Module);
	}
	if !matches!(module.get_export("memory"), Some(ExternType::Memory(_)))
		|| !matches!(module.get_export("mashcord_alloc"), Some(ExternType::Func(ty)) if ty == FuncType::new([ValType::I32], [ValType::I32]))
		|| !matches!(module.get_export("mashcord_invoke"), Some(ExternType::Func(ty)) if ty == FuncType::new([ValType::I32, ValType::I32], [ValType::I64]))
	{
		return Err(Error::Module);
	}
	Ok(module)
}

fn instantiate_cached(bytes: &[u8]) -> Result<(Store<StoreLimits>, Instance), Error> {
	if bytes.len() > MAX_MODULE_BYTES {
		return Err(Error::Limit);
	}
	if let Some((engine, module)) = MODULE_CACHE.with(|cache| cache.borrow_mut().get(bytes)) {
		return instantiate(&engine, &module);
	}
	let engine = engine();
	let module = module(&engine, bytes)?;
	let instance = instantiate(&engine, &module)?;
	MODULE_CACHE.with(|cache| cache.borrow_mut().insert(bytes, engine, module));
	Ok(instance)
}

pub(crate) fn validate_module(bytes: &[u8]) -> Result<(), Error> {
	instantiate_cached(bytes).map(|_| ())
}

// Classify only engine-owned codes: never surface Wasm-provided text or input/output bytes.
fn execution_error(error: wasmi::Error) -> Error {
	match error.as_trap_code() {
		Some(TrapCode::OutOfFuel) => Error::Fuel,
		Some(TrapCode::GrowthOperationLimited | TrapCode::OutOfSystemMemory) => Error::Memory,
		Some(TrapCode::StackOverflow) => Error::Stack,
		Some(_) => Error::Trap,
		None => match error.kind() {
			wasmi::errors::ErrorKind::Memory(_) | wasmi::errors::ErrorKind::Table(_) => {
				Error::Memory
			}
			_ => Error::Execution,
		},
	}
}

fn instantiate(engine: &Engine, module: &Module) -> Result<(Store<StoreLimits>, Instance), Error> {
	let limits = StoreLimitsBuilder::new()
		.memory_size(MEMORY_BYTES)
		.memories(1)
		.tables(1)
		.table_elements(4096)
		.instances(1)
		.trap_on_grow_failure(true)
		.build();
	let mut store = Store::new(engine, limits);
	store.limiter(|limits| limits);
	store.set_fuel(FUEL).map_err(|_| Error::Execution)?;
	let instance = Linker::new(engine)
		.instantiate_and_start(&mut store, module)
		.map_err(execution_error)?;
	Ok((store, instance))
}

/// Execute once, on the host worker. All Wasm state is dropped before returning.
/// ABI: `mashcord_alloc(i32) -> i32`, `mashcord_invoke(i32, i32) -> i64`.
/// The result packs the output pointer in its high 32 bits and byte length in its low 32 bits.
pub fn invoke(package: &Package, input: &Invocation) -> Result<Output, Error> {
	if package.manifest.kind != ExtensionKind::Plugin || package.theme.is_some() {
		return Err(Error::Invalid);
	}
	package.manifest.validate()?;
	input
		.validate(&package.manifest)
		.map_err(|error| match error {
			Error::Invalid => Error::Input,
			Error::Limit => Error::InputLimit,
			other => other,
		})?;
	#[derive(serde::Serialize)]
	struct HostInvocation<'a> {
		#[serde(flatten)]
		input: &'a Invocation,
		host: crate::HostInfo,
	}
	let bytes = serde_json::to_vec(&HostInvocation {
		input,
		host: crate::HostInfo::current(),
	})
	.map_err(|_| Error::Input)?;
	if bytes.len() > MAX_IO_BYTES {
		return Err(Error::InputLimit);
	}
	let (mut store, instance) = instantiate_cached(&package.wasm)?;
	let memory = instance.get_memory(&store, "memory").ok_or(Error::Module)?;
	let alloc = instance
		.get_typed_func::<i32, i32>(&store, "mashcord_alloc")
		.map_err(|_| Error::Module)?;
	let run = instance
		.get_typed_func::<(i32, i32), i64>(&store, "mashcord_invoke")
		.map_err(|_| Error::Module)?;
	let pointer = alloc
		.call(&mut store, bytes.len() as i32)
		.map_err(execution_error)?;
	memory
		.write(&mut store, pointer as u32 as usize, &bytes)
		.map_err(|_| Error::Trap)?;
	let packed = run
		.call(&mut store, (pointer, bytes.len() as i32))
		.map_err(execution_error)? as u64;
	let length = packed as u32 as usize;
	if length == 0 {
		return Err(Error::Handler);
	}
	if length > MAX_IO_BYTES {
		return Err(Error::OutputLimit);
	}
	let mut bytes = vec![0; length];
	memory
		.read(&store, (packed >> 32) as usize, &mut bytes)
		.map_err(|_| Error::Output)?;
	let output: Output = serde_json::from_slice(&bytes).map_err(|_| Error::Output)?;
	output
		.validate(&package.manifest, input)
		.map_err(|error| match error {
			Error::Limit => Error::OutputLimit,
			Error::Invalid => Error::Output,
			other => other,
		})?;
	Ok(output)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn module_cache_enforces_entry_and_byte_bounds_with_lru_eviction() {
		let package = crate::parse_package(include_bytes!(
			"../../../extensions/plugins/packages/message-delete-protector.mashcord-extension"
		))
		.expect("bundled package parses");
		let engine = engine();
		let compiled = module(&engine, &package.wasm).expect("valid module");

		let mut cache = ModuleCache::default();
		for id in 0_u16..=(MAX_CACHED_MODULES as u16 + 2) {
			cache.insert(&id.to_le_bytes(), engine.clone(), compiled.clone());
			assert!(cache.entries.len() <= MAX_CACHED_MODULES);
			assert!(cache.bytes <= MAX_CACHED_MODULE_BYTES);
		}
		assert_eq!(cache.entries.len(), MAX_CACHED_MODULES);
		// Touch the oldest surviving key so it moves to the back of the LRU queue.
		let oldest_surviving = 3_u16.to_le_bytes();
		assert!(cache.get(&oldest_surviving).is_some());
		cache.insert(&999_u16.to_le_bytes(), engine.clone(), compiled.clone());
		assert!(
			cache.get(&oldest_surviving).is_some(),
			"recently accessed module should survive entry-count eviction"
		);

		let mut byte_cache = ModuleCache::default();
		for id in 0_u16..=(MAX_CACHED_MODULE_BYTES / package.wasm.len().max(1) + 2) as u16 {
			let mut key = package.wasm.clone();
			key.extend_from_slice(&id.to_le_bytes());
			byte_cache.insert(&key, engine.clone(), compiled.clone());
			assert!(byte_cache.bytes <= MAX_CACHED_MODULE_BYTES);
		}
		let oldest_byte_key = byte_cache.entries.front().unwrap().0.to_vec();
		assert!(byte_cache.get(&oldest_byte_key).is_some());
		let mut replacement = package.wasm.clone();
		replacement.extend_from_slice(&u16::MAX.to_le_bytes());
		byte_cache.insert(&replacement, engine.clone(), compiled.clone());
		assert!(
			byte_cache.get(&oldest_byte_key).is_some(),
			"recently accessed module should survive byte-budget eviction"
		);

		let oversized = vec![0_u8; MAX_CACHED_MODULE_BYTES + 1];
		let before_bytes = byte_cache.bytes;
		byte_cache.insert(&oversized, engine, compiled);
		assert_eq!(byte_cache.bytes, before_bytes);
	}
}
