use crate::{Error, ExtensionKind, Invocation, MAX_IO_BYTES, MAX_MODULE_BYTES, Output, Package};
use wasmi::{
	Config, EnforcedLimits, Engine, ExternType, FuncType, Instance, Linker, Module, Store,
	StoreLimits, StoreLimitsBuilder, TrapCode, ValType,
};

const MEMORY_BYTES: usize = 16 * 1024 * 1024;
const FUEL: u64 = 10_000_000;
const MAX_CACHED_MODULES: usize = crate::MAX_PLUGINS;
const MAX_CACHED_MODULE_BYTES: usize = 2 * 1024 * 1024;

struct CachedModule {
	fingerprint: u64,
	wasm: Box<[u8]>,
	engine: Engine,
	module: Module,
}

fn fingerprint(bytes: &[u8]) -> u64 {
	let mut hash = (bytes.len() as u64) ^ 0xcbf2_9ce4_8422_2325;
	let mut mix = |slice: &[u8]| {
		for &byte in slice {
			hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
		}
	};
	if bytes.len() <= 24 {
		mix(bytes);
	} else {
		let mid = bytes.len() / 2;
		if let Some(head) = bytes.get(..8) {
			mix(head);
		}
		if let Some(middle) = bytes.get(mid - 4..mid + 4) {
			mix(middle);
		}
		if let Some(tail) = bytes.get(bytes.len() - 8..) {
			mix(tail);
		}
	}
	hash
}

#[derive(Default)]
struct ModuleCache {
	entries: std::collections::VecDeque<CachedModule>,
	bytes: usize,
}

impl ModuleCache {
	fn touch(&mut self, fp: u64, wasm: &[u8]) -> Option<&CachedModule> {
		let index = self.entries.iter().rposition(|entry| {
			entry.fingerprint == fp && entry.wasm.len() == wasm.len() && entry.wasm.as_ref() == wasm
		})?;
		if index + 1 < self.entries.len() {
			let entry = self.entries.remove(index)?;
			self.entries.push_back(entry);
		}
		self.entries.back()
	}

	fn get(&mut self, wasm: &[u8]) -> Option<(&Engine, &Module)> {
		let entry = self.touch(fingerprint(wasm), wasm)?;
		Some((&entry.engine, &entry.module))
	}

	fn insert(&mut self, wasm: &[u8], engine: Engine, module: Module) {
		if wasm.len() > MAX_CACHED_MODULE_BYTES {
			return;
		}
		let fp = fingerprint(wasm);
		if self.touch(fp, wasm).is_some() {
			return;
		}
		while self.entries.len() >= MAX_CACHED_MODULES
			|| self.bytes.saturating_add(wasm.len()) > MAX_CACHED_MODULE_BYTES
		{
			let Some(evicted) = self.entries.pop_front() else {
				break;
			};
			self.bytes = self.bytes.saturating_sub(evicted.wasm.len());
		}
		self.bytes += wasm.len();
		self.entries.push_back(CachedModule {
			fingerprint: fp,
			wasm: wasm.into(),
			engine,
			module,
		});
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
	let cached = MODULE_CACHE.with(|cache| {
		cache
			.borrow_mut()
			.get(bytes)
			.map(|(engine, module)| (engine.clone(), module.clone()))
	});
	if let Some((engine, module)) = cached {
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

fn bounded_json_vec(value: &impl serde::Serialize, limit: usize) -> Result<Vec<u8>, Error> {
	struct BoundedVec {
		buf: Vec<u8>,
		limit: usize,
	}
	impl std::io::Write for BoundedVec {
		fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
			if bytes.len() > self.limit.saturating_sub(self.buf.len()) {
				return Err(std::io::ErrorKind::WriteZero.into());
			}
			self.buf.extend_from_slice(bytes);
			Ok(bytes.len())
		}
		fn flush(&mut self) -> std::io::Result<()> {
			Ok(())
		}
	}
	let mut writer = BoundedVec {
		buf: Vec::new(),
		limit,
	};
	serde_json::to_writer(&mut writer, value).map_err(|error| {
		if error.io_error_kind() == Some(std::io::ErrorKind::WriteZero) {
			Error::InputLimit
		} else {
			Error::Input
		}
	})?;
	Ok(writer.buf)
}

/// Execute once, on the host worker. All Wasm state is dropped before returning.
/// ABI: `mashcord_alloc(i32) -> i32`, `mashcord_invoke(i32, i32) -> i64`.
/// The result packs the output pointer in its high 32 bits and byte length in its low 32 bits.
pub fn invoke(package: &Package, input: &Invocation) -> Result<Output, Error> {
	if package.manifest.kind != ExtensionKind::Plugin
		|| package.theme.is_some()
		|| !package.background_image.is_empty()
		|| !package.cover_image.is_empty()
	{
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
	let bytes = bounded_json_vec(
		&HostInvocation {
			input,
			host: crate::HostInfo::current(),
		},
		MAX_IO_BYTES,
	)?;
	let input_len = i32::try_from(bytes.len()).map_err(|_| Error::InputLimit)?;
	let (mut store, instance) = instantiate_cached(&package.wasm)?;
	let memory = instance.get_memory(&store, "memory").ok_or(Error::Module)?;
	let alloc = instance
		.get_typed_func::<i32, i32>(&store, "mashcord_alloc")
		.map_err(|_| Error::Module)?;
	let run = instance
		.get_typed_func::<(i32, i32), i64>(&store, "mashcord_invoke")
		.map_err(|_| Error::Module)?;
	let pointer = alloc.call(&mut store, input_len).map_err(execution_error)?;
	let input_offset = usize::try_from(pointer as u32).map_err(|_| Error::Trap)?;
	memory
		.write(&mut store, input_offset, &bytes)
		.map_err(|_| Error::Trap)?;
	let packed = run
		.call(&mut store, (pointer, input_len))
		.map_err(execution_error)? as u64;
	let length = usize::try_from(packed as u32).map_err(|_| Error::OutputLimit)?;
	if length == 0 {
		return Err(Error::Handler);
	}
	if length > MAX_IO_BYTES {
		return Err(Error::OutputLimit);
	}
	let output_offset = usize::try_from(packed >> 32).map_err(|_| Error::Output)?;
	output_offset.checked_add(length).ok_or(Error::Output)?;
	let mut output_bytes = vec![0; length];
	memory
		.read(&store, output_offset, &mut output_bytes)
		.map_err(|_| Error::Output)?;
	let output: Output = serde_json::from_slice(&output_bytes).map_err(|_| Error::Output)?;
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

		// Entry-count cap + LRU touch with small keys (well below MAX_CACHED_MODULE_BYTES).
		let mut cache = ModuleCache::default();
		for id in 0..=(MAX_CACHED_MODULES + 2) {
			let key = (id as u32).to_le_bytes();
			cache.insert(&key, engine.clone(), compiled.clone());
			assert!(cache.entries.len() <= MAX_CACHED_MODULES);
			assert!(cache.bytes <= MAX_CACHED_MODULE_BYTES);
		}
		assert_eq!(cache.entries.len(), MAX_CACHED_MODULES);
		// Entries 0, 1, 2 were evicted; 3 is the oldest surviving entry.
		assert!(cache.get(&0_u32.to_le_bytes()).is_none());
		let oldest_surviving = 3_u32.to_le_bytes();
		assert!(cache.get(&oldest_surviving).is_some());
		cache.insert(&u32::MAX.to_le_bytes(), engine.clone(), compiled.clone());
		assert!(
			cache.get(&oldest_surviving).is_some(),
			"recently accessed module should survive entry-count eviction"
		);

		// Byte-budget cap + LRU eviction with larger keys.
		let mut byte_cache = ModuleCache::default();
		let chunk = (MAX_CACHED_MODULE_BYTES / 3).max(package.wasm.len());
		let mut keys = Vec::new();
		for id in 0..5_u8 {
			let mut key = vec![id; chunk];
			key[0] = id;
			byte_cache.insert(&key, engine.clone(), compiled.clone());
			assert!(byte_cache.bytes <= MAX_CACHED_MODULE_BYTES);
			keys.push(key);
		}
		assert!(byte_cache.get(&keys[0]).is_none());
		assert!(byte_cache.get(&keys[4]).is_some());

		let oversized = vec![0_u8; MAX_CACHED_MODULE_BYTES + 1];
		let before_bytes = byte_cache.bytes;
		byte_cache.insert(&oversized, engine, compiled);
		assert_eq!(byte_cache.bytes, before_bytes);
	}
}
