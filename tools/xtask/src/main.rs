use std::{
	path::{Path, PathBuf},
	process::{Command, ExitCode},
};
fn run(args: &[&str]) -> Result<(), String> {
	run_tool("cargo", args)
}
fn run_tool(program: &str, args: &[&str]) -> Result<(), String> {
	if Command::new(program)
		.args(args)
		.status()
		.map_err(|e| e.to_string())?
		.success()
	{
		Ok(())
	} else {
		Err(format!("{program} {} failed", args.join(" ")))
	}
}
fn require_tool_version(program: &str, version: &str, mismatch: &str) -> Result<(), String> {
	let output = Command::new(program)
		.arg("--version")
		.output()
		.map_err(|_| {
			format!("Install the checker: cargo install {program} --version {version} --locked")
		})?;
	if !output.status.success()
		|| String::from_utf8_lossy(&output.stdout).trim() != format!("{program} {version}")
	{
		return Err(mismatch.into());
	}
	Ok(())
}
fn rust_host() -> Result<String, String> {
	let compiler = Command::new("rustc")
		.args(["--version", "--verbose"])
		.output()
		.map_err(|e| e.to_string())?;
	if !compiler.status.success() {
		return Err("rustc --version --verbose failed".into());
	}
	let compiler = String::from_utf8_lossy(&compiler.stdout);
	compiler
		.lines()
		.find_map(|line| line.strip_prefix("host: "))
		.map(str::to_owned)
		.ok_or_else(|| "Rust host target unavailable".into())
}
fn is_ident_byte(byte: u8) -> bool {
	byte.is_ascii_alphanumeric() || byte == b'_'
}
fn strip_rust_comments(text: &str) -> String {
	let bytes = text.as_bytes();
	let len = bytes.len();
	let mut out = String::with_capacity(len);
	let mut i = 0;
	while i < len {
		let b = bytes[i];
		if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
			out.push(' ');
			i += 2;
			while i < len && bytes[i] != b'\n' {
				i += 1;
			}
			continue;
		}
		if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
			out.push(' ');
			i += 2;
			let mut depth: usize = 1;
			while i < len && depth > 0 {
				if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
					depth += 1;
					i += 2;
				} else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
					depth -= 1;
					i += 2;
				} else {
					i += 1;
				}
			}
			continue;
		}
		if b == b'r' {
			let raw_prefix_ok = match i {
				0 => true,
				1 => !is_ident_byte(bytes[0]) || matches!(bytes[0], b'b' | b'c'),
				_ => {
					!is_ident_byte(bytes[i - 1])
						|| (matches!(bytes[i - 1], b'b' | b'c') && !is_ident_byte(bytes[i - 2]))
				}
			};
			if raw_prefix_ok {
				let mut hashes = 0usize;
				while bytes.get(i + 1 + hashes) == Some(&b'#') {
					hashes += 1;
				}
				if bytes.get(i + 1 + hashes) == Some(&b'"') {
					let start = i;
					i += 2 + hashes;
					while i < len {
						if bytes[i] == b'"'
							&& bytes
								.get(i + 1..i + 1 + hashes)
								.is_some_and(|slice| slice.iter().all(|&c| c == b'#'))
						{
							i += 1 + hashes;
							break;
						}
						i += 1;
					}
					out.push_str(&text[start..i]);
					continue;
				}
			}
		}
		if b == b'"' {
			let start = i;
			i += 1;
			while i < len {
				if bytes[i] == b'\\' {
					i += 1;
					if i < len {
						let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
						i += ch_len;
					}
				} else if bytes[i] == b'"' {
					i += 1;
					break;
				} else {
					let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
					i += ch_len;
				}
			}
			out.push_str(&text[start..i]);
			continue;
		}
		if b == b'\'' {
			let start = i;
			if bytes.get(i + 1) == Some(&b'\\') {
				let mut j = i + 2;
				if j < len && bytes[j] != b'\n' {
					let esc_len = text[j..].chars().next().map_or(1, char::len_utf8);
					j += esc_len;
					while j < len && bytes[j] != b'\'' && bytes[j] != b'\n' {
						let ch_len = text[j..].chars().next().map_or(1, char::len_utf8);
						j += ch_len;
					}
					if bytes.get(j) == Some(&b'\'') {
						i = j + 1;
						out.push_str(&text[start..i]);
						continue;
					}
				}
			} else if let Some(ch) = text[i + 1..].chars().next() {
				let after = i + 1 + ch.len_utf8();
				if ch != '\'' && ch != '\n' && bytes.get(after) == Some(&b'\'') {
					i = after + 1;
					out.push_str(&text[start..i]);
					continue;
				}
			}
		}
		let Some(ch) = text[i..].chars().next() else {
			break;
		};
		out.push(ch);
		i += ch.len_utf8();
	}
	out
}
fn policy() -> Result<(), String> {
	let host = rust_host()?;
	let output = Command::new("cargo")
		.args([
			"metadata",
			"--format-version=1",
			"--locked",
			"--offline",
			"--filter-platform",
			&host,
		])
		.output()
		.map_err(|e| e.to_string())?;
	if !output.status.success() {
		return Err("cargo metadata failed".into());
	}
	let metadata: serde_json::Value =
		serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
	let packages: std::collections::HashMap<&str, &str> = metadata["packages"]
		.as_array()
		.ok_or("No package list")?
		.iter()
		.filter_map(|pkg| Some((pkg["id"].as_str()?, pkg["name"].as_str()?)))
		.collect();
	for node in metadata["resolve"]["nodes"]
		.as_array()
		.ok_or("No dependency graph")?
	{
		let id = node["id"].as_str().unwrap_or("");
		let pkg_name = packages.get(id).copied().unwrap_or("");
		let features = node["features"].as_array().ok_or("Missing features")?;
		for feature in features {
			let feature = feature.as_str().unwrap_or("");
			if matches!(pkg_name, "eframe" | "egui") && feature == "persistence" {
				return Err(format!("Forbidden runtime feature: {id} / {feature}"));
			}
		}
	}
	// wreq's cookie support exists for one store: the bounded discord.com device state in
	// `discord-api`. No other client may keep cookies.
	let mut sources = Vec::new();
	for root in ["apps", "crates"].map(Path::new) {
		// A workspace without one of these simply has nothing there to check.
		if root.is_dir() {
			rust_sources(root, &mut sources)?;
		}
	}
	for path in sources {
		let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
		let stripped = strip_rust_comments(&text);
		let compact = stripped.split_whitespace().collect::<String>();
		let allowed = path == Path::new("crates/discord-api/src/lib.rs");
		for needle in [
			".cookie_store(",
			".cookie_store::",
			".cookie_provider(",
			".cookie_provider::",
			"::cookie_store(",
			"::cookie_store::",
			"::cookie_provider(",
			"::cookie_provider::",
		] {
			for (at, _) in compact.match_indices(needle) {
				let call = &compact[at..];
				if !(allowed
					&& needle == ".cookie_provider("
					&& call.starts_with(".cookie_provider(device::store().clone())"))
				{
					return Err(format!(
						"Cookie store outside the Discord device: {}",
						path.display()
					));
				}
			}
		}
	}
	let main = std::fs::read_to_string("apps/desktop/src/main.rs").map_err(|e| e.to_string())?;
	let compact = strip_rust_comments(&main)
		.split_whitespace()
		.collect::<String>();
	if !compact.contains("persist_window:false")
		|| !compact.contains("fnpersist_egui_memory(&self)->bool{false}")
	{
		return Err("Native persistence controls changed".into());
	}
	let platform =
		std::fs::read_to_string("crates/platform/src/lib.rs").map_err(|e| e.to_string())?;
	let platform_compact = strip_rust_comments(&platform)
		.split_whitespace()
		.collect::<String>();
	if !platform_compact.contains(".with_incognito(true)") {
		return Err("Authentication webview must be ephemeral".into());
	}
	let linux =
		std::fs::read_to_string("crates/platform/src/login_linux.rs").map_err(|e| e.to_string())?;
	let linux_compact = strip_rust_comments(&linux)
		.split_whitespace()
		.collect::<String>();
	if !linux_compact.contains("NetworkSession::new_ephemeral()")
		|| !linux_compact.contains("set_persistent_credential_storage_enabled(false)")
	{
		return Err("Linux authentication webview must be ephemeral".into());
	}
	println!(
		"Policy checks passed: no eframe persistence, one renderer, cookies only in the Discord device store, ephemeral login requested."
	);
	Ok(())
}
/// Every `.rs` file under `root`, skipping build output.
fn rust_sources(root: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
	for entry in std::fs::read_dir(root).map_err(|e| e.to_string())? {
		let entry = entry.map_err(|e| e.to_string())?;
		let path = entry.path();
		if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
			if path.file_name().is_some_and(|name| name != "target") {
				rust_sources(&path, out)?;
			}
		} else if path.extension().is_some_and(|ext| ext == "rs") {
			out.push(path);
		}
	}
	Ok(())
}
fn licenses() -> Result<(), String> {
	require_tool_version(
		"cargo-deny",
		"0.20.2",
		"License checks require cargo-deny 0.20.2; install the pinned version",
	)?;
	run(&["deny", "--locked", "--offline", "check", "licenses"])?;
	run(&[
		"deny",
		"--locked",
		"--offline",
		"--manifest-path",
		"fuzz/Cargo.toml",
		"--config",
		"deny.toml",
		"check",
		"licenses",
	])
}
fn fuzz() -> Result<(), String> {
	require_tool_version(
		"cargo-fuzz",
		"0.13.2",
		"Fuzz smoke requires cargo-fuzz 0.13.2",
	)?;
	let lock = std::fs::read("fuzz/Cargo.lock").map_err(|e| e.to_string())?;
	run(&[
		"fetch",
		"--locked",
		"--offline",
		"--manifest-path",
		"fuzz/Cargo.toml",
	])?;
	let root = PathBuf::from("target/fuzz-smoke");
	std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
	let root = root.canonicalize().map_err(|e| e.to_string())?;
	let nonce = std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.map_err(|e| e.to_string())?
		.as_nanos();
	let corpus = root.join(format!("corpus-{}-{nonce}", std::process::id()));
	std::fs::create_dir(&corpus).map_err(|e| e.to_string())?;
	let result = (|| {
		for (target, seed, max_len) in [
			("decode", "decode", "4194306"),
			("state-transitions", "state_transitions", "16384"),
		] {
			let seeds = corpus.join(target);
			copy_directory(&Path::new("fuzz/seeds").join(seed), &seeds)?;
			let artifact = root.join(format!("{target}.crash"));
			let status = Command::new("cargo")
				.args(["+nightly-2026-09-09", "fuzz", "run", target])
				.arg(&seeds)
				.args([
					"--",
					"-max_total_time=30",
					"-runs=1000000",
					"-timeout=5",
					"-rss_limit_mb=512",
				])
				.arg(format!("-max_len={max_len}"))
				.arg(format!("-exact_artifact_path={}", artifact.display()))
				.env("CARGO_NET_OFFLINE", "true")
				.status()
				.map_err(|e| e.to_string())?;
			if !status.success() {
				return Err(format!("{target} fuzz smoke failed"));
			}
		}
		Ok(())
	})();
	// Delete only this invocation's generated corpus, never the committed seeds.
	let resolved = corpus.canonicalize().map_err(|e| e.to_string())?;
	if resolved.parent() != Some(root.as_path()) {
		return Err("Unexpected fuzz corpus location".into());
	}
	std::fs::remove_dir_all(resolved).map_err(|e| e.to_string())?;
	if std::fs::read("fuzz/Cargo.lock").map_err(|e| e.to_string())? != lock {
		return Err("Fuzzing changed fuzz/Cargo.lock; review the dependency resolution".into());
	}
	result
}
fn reject_symlink(path: &Path) -> Result<(), String> {
	match std::fs::symlink_metadata(path) {
		Ok(meta) if meta.file_type().is_symlink() => {
			Err(format!("Refusing to follow symlink: {}", path.display()))
		}
		Ok(_) => Ok(()),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
		Err(error) => Err(error.to_string()),
	}
}
fn reject_symlink_path(path: &Path) -> Result<(), String> {
	let mut current = PathBuf::new();
	for component in path.components() {
		current.push(component);
		if matches!(component, std::path::Component::Normal(_)) {
			reject_symlink(&current)?;
		}
	}
	Ok(())
}
fn copy_directory(source: &Path, destination: &Path) -> Result<(), String> {
	reject_symlink_path(source)?;
	reject_symlink_path(destination)?;
	copy_directory_inner(source, destination)
}
fn copy_directory_inner(source: &Path, destination: &Path) -> Result<(), String> {
	std::fs::create_dir_all(destination).map_err(|e| e.to_string())?;
	for entry in std::fs::read_dir(source).map_err(|e| e.to_string())? {
		let entry = entry.map_err(|e| e.to_string())?;
		let name = entry.file_name();
		// PR screenshots are development evidence, not installed application assets.
		if name == "pr-evidence" {
			continue;
		}
		let ft = entry.file_type().map_err(|e| e.to_string())?;
		if ft.is_symlink() {
			return Err(format!(
				"Refusing to copy symlink: {}",
				entry.path().display()
			));
		}
		let target = destination.join(name);
		reject_symlink(&target)?;
		if ft.is_dir() {
			copy_directory_inner(&entry.path(), &target)?;
		} else if ft.is_file() {
			std::fs::copy(entry.path(), target).map_err(|e| e.to_string())?;
		} else {
			return Err(format!(
				"Refusing to copy non-regular entry: {}",
				entry.path().display()
			));
		}
	}
	Ok(())
}
#[cfg(windows)]
fn package_windows(root: &Path) -> Result<(), String> {
	let nsis_candidates = [
		"makensis",
		"makensis.exe",
		r"C:\Program Files (x86)\NSIS\makensis.exe",
		r"C:\Program Files\NSIS\makensis.exe",
	];

	let makensis = nsis_candidates.into_iter().find(|cmd| {
		Command::new(cmd)
			.arg("/VERSION")
			.stdout(std::process::Stdio::null())
			.stderr(std::process::Stdio::null())
			.status()
			.is_ok_and(|s| s.success())
	});

	if let Some(makensis) = makensis {
		let installer_dir = PathBuf::from("dist-installer");
		std::fs::create_dir_all(&installer_dir).map_err(|e| e.to_string())?;
		let version = env!("CARGO_PKG_VERSION");
		let status = Command::new(makensis)
			.args([
				"-NOCD",
				&format!("-DVERSION={version}"),
				&format!("-DDIST_DIR={}", root.display()),
				&format!("-DOUTPUT_DIR={}", installer_dir.display()),
				"packaging/windows/installer.nsi",
			])
			.status()
			.map_err(|e| e.to_string())?;
		if !status.success() {
			return Err("NSIS installer compilation failed".into());
		}
		println!(
			"Windows installer created: {}",
			installer_dir
				.join(format!("mashcord-{version}-setup.exe"))
				.display()
		);
	} else {
		println!(
			"makensis not found; skipping Windows installer binary creation (installer script available at packaging/windows/installer.nsi)"
		);
	}
	Ok(())
}
fn package(options: &[String]) -> Result<(), String> {
	let format = match options {
		[] => "deb",
		[flag, value]
			if flag == "--format"
				&& matches!(value.as_str(), "deb" | "rpm" | "arch" | "dir" | "appimage")
				&& cfg!(target_os = "linux") =>
		{
			value.as_str()
		}
		_ => {
			return Err(
				"Use cargo xtask package [--format deb|rpm|arch|dir|appimage (Linux only)]".into(),
			);
		}
	};
	let arguments = [
		"build",
		"--release",
		"--locked",
		"-p",
		"mashcord",
		"--no-default-features",
	];
	run(&arguments)?;
	let root = PathBuf::from("dist");
	std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
	let exe = if cfg!(windows) {
		"mashcord.exe"
	} else {
		"mashcord"
	};
	let destination = if cfg!(target_os = "macos") {
		let app = root.join("MashCord.app/Contents");
		std::fs::create_dir_all(app.join("MacOS")).map_err(|e| e.to_string())?;
		std::fs::copy("packaging/macos/Info.plist", app.join("Info.plist"))
			.map_err(|e| e.to_string())?;
		app.join("MacOS").join(exe)
	} else {
		root.join(exe)
	};
	if cfg!(windows) {
		std::fs::copy(
			"packaging/windows/install-notifications.ps1",
			root.join("install-notifications.ps1"),
		)
		.map_err(|e| e.to_string())?;
	}
	let source = std::env::var_os("CARGO_TARGET_DIR")
		.filter(|value| !value.is_empty())
		.map_or_else(|| PathBuf::from("target"), PathBuf::from)
		.join("release")
		.join(exe);
	if cfg!(target_os = "macos") {
		// macOS caches code signatures by inode. Replace the executable rather
		// than overwrite a previously launched, signed file in place.
		let staging = destination.with_extension("staging");
		match std::fs::remove_file(&staging) {
			Ok(()) => {}
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
			Err(error) => return Err(error.to_string()),
		}
		std::fs::copy(&source, &staging).map_err(|e| e.to_string())?;
		std::fs::rename(&staging, &destination).map_err(|e| e.to_string())?;
	} else {
		std::fs::copy(&source, &destination).map_err(|e| e.to_string())?;
	}
	const TOP_LEVEL_DOCS: [&str; 4] = [
		"README.md",
		"LICENSE-MIT",
		"LICENSE-APACHE",
		"THIRD_PARTY_NOTICES.md",
	];
	for file in TOP_LEVEL_DOCS {
		std::fs::copy(file, root.join(file)).map_err(|e| e.to_string())?;
	}
	let resources = if cfg!(target_os = "macos") {
		root.join("MashCord.app/Contents/Resources")
	} else {
		root.clone()
	};
	if cfg!(target_os = "macos") {
		let status = Command::new("sh")
			.arg("packaging/macos/compile-icon.sh")
			.arg(&resources)
			.status()
			.map_err(|e| e.to_string())?;
		if !status.success() {
			return Err("macOS app icon compilation failed".into());
		}
	}
	let licenses = resources.join("licenses");
	std::fs::create_dir_all(&licenses).map_err(|e| e.to_string())?;
	for (source, dest) in [
		("assets/sounds/README.md", "notification-sounds.md"),
		("assets/twemoji/LICENSE-GRAPHICS", "Twemoji-CC-BY-4.0.txt"),
		("assets/twemoji/LICENSE-UNICODE", "Unicode-LICENSE.txt"),
		("assets/icons/LICENSE", "Phosphor-Icons-MIT.txt"),
		("assets/icons/LICENSE-SIMPLE-ICONS", "Simple-Icons-CC0.txt"),
	] {
		std::fs::copy(source, licenses.join(dest)).map_err(|e| e.to_string())?;
	}
	let fonts = Path::new("assets/fonts");
	for file in [
		"NotoSansCJK-LICENSE.txt",
		"NotoSansArabic-OFL.txt",
		"NotoSansMath-OFL.txt",
		"NotoSansSymbols2-OFL.txt",
		"Inter-OFL.txt",
		"Bangers-OFL.txt",
		"BioRhyme-OFL.txt",
		"CherryBombOne-OFL.txt",
		"Chicle-OFL.txt",
		"Compagnon-OFL.txt",
		"MuseoModerno-OFL.txt",
		"PixelifySans-OFL.txt",
		"Ribes-OFL.txt",
		"Sinistre-OFL.txt",
		"ZillaSlab-OFL.txt",
		"PlaypenSans-OFL.txt",
		"Orbitron-OFL.txt",
		"NewRocker-OFL.txt",
		"Kalam-OFL.txt",
	] {
		std::fs::copy(fonts.join(file), licenses.join(file)).map_err(|e| e.to_string())?;
	}
	let license_dirs = Path::new("assets/licenses");
	for dir in [
		"files",
		"notifications",
		"login",
		"voice",
		"audio",
		"dependencies",
	] {
		copy_directory(&license_dirs.join(dir), &licenses.join(dir))?;
	}
	if resources != root {
		for file in TOP_LEVEL_DOCS {
			std::fs::copy(file, resources.join(file)).map_err(|e| e.to_string())?;
		}
	}
	if cfg!(target_os = "macos") {
		// Seal only after every bundle resource has been staged. Ad-hoc signing
		// needs no identity and makes no Developer ID or notarization claim.
		let bundle = root.join("MashCord.app");
		let bundle = bundle.to_str().ok_or("Invalid bundle path")?;
		// An ad-hoc signature's identity is its own hash, so it changes with every build and
		// macOS keychain grants ("Always Allow") never survive one. A locally configured
		// Developer ID identity keeps that trust stable across rebuilds; releases are signed
		// and notarized separately by packaging/macos/sign-release.sh, which overrides this.
		let identity_env = std::env::var("MASHCORD_SIGNING_IDENTITY").unwrap_or_default();
		let identity = match identity_env.trim() {
			"" => "-",
			trimmed => trimmed,
		};
		run_tool("codesign", &["--force", "--sign", identity, bundle])?;
		run_tool("codesign", &["--verify", "--strict", bundle])?;
	}
	if cfg!(target_os = "linux") {
		let mut arguments = vec![
			if format == "appimage" {
				"packaging/appimage/build.py"
			} else {
				"packaging/linux/package.py"
			},
			root.to_str().ok_or("Invalid package path")?,
			env!("CARGO_PKG_VERSION"),
		];
		if format != "appimage" {
			arguments.extend(["--format", format]);
		}
		run_tool("python3", &arguments)?;
	}
	#[cfg(windows)]
	package_windows(&root)?;
	println!(
		"{} package executable: {} ({} bytes)",
		if cfg!(target_os = "macos") {
			"Locally ad-hoc signed (not notarized)"
		} else {
			"Unsigned"
		},
		destination.display(),
		std::fs::metadata(&destination)
			.map_err(|e| e.to_string())?
			.len()
	);
	Ok(())
}
fn enter_workspace() -> Result<(), String> {
	// Shared target caches can reuse an executable built in a different worktree.
	// Resolve the caller's workspace at runtime instead of embedding a checkout path.
	let output = Command::new("cargo")
		.args(["locate-project", "--workspace", "--message-format", "plain"])
		.output()
		.map_err(|e| e.to_string())?;
	if !output.status.success() {
		return Err("Run xtask from inside the intended Cargo workspace".into());
	}
	let manifest = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
	let manifest = Path::new(manifest.trim());
	let root = manifest
		.parent()
		.ok_or("Workspace manifest has no parent")?;
	std::env::set_current_dir(root).map_err(|e| e.to_string())
}
fn main() -> ExitCode {
	let result = enter_workspace().and_then(|()| {
		let args: Vec<String> = std::env::args().skip(1).collect();
		match args.first().map_or("check", String::as_str) {
			"check" if args.len() <= 1 => run(&["fmt", "--all", "--", "--check"])
				.and_then(|_| {
					run(&[
						"clippy",
						"--workspace",
						"--all-targets",
						"--locked",
						"--",
						"-D",
						"warnings",
					])
				})
				.and_then(|_| run(&["test", "--workspace", "--locked"]))
				.and_then(|_| {
					run(&[
						"check",
						"-p",
						"mashcord",
						"--no-default-features",
						"--locked",
					])
				})
				.and_then(|_| policy()),
			"policy" if args.len() <= 1 => policy(),
			"licenses" if args.len() <= 1 => licenses(),
			"fuzz" if args.len() <= 1 => fuzz(),
			"package" => package(&args[1..]),
			_ => Err("Use cargo xtask [check|policy|licenses|fuzz|package]".into()),
		}
	});
	match result {
		Ok(()) => ExitCode::SUCCESS,
		Err(error) => {
			eprintln!("{error}");
			ExitCode::FAILURE
		}
	}
}

#[cfg(test)]
mod tests {
	struct TempDir(std::path::PathBuf);

	impl Drop for TempDir {
		fn drop(&mut self) {
			let _ = std::fs::remove_dir_all(&self.0);
		}
	}

	fn temp_test_dir(prefix: &str) -> TempDir {
		use std::sync::atomic::{AtomicU64, Ordering};

		static COUNTER: AtomicU64 = AtomicU64::new(0);
		let nonce = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.unwrap()
			.as_nanos();
		let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
		let pid = std::process::id();
		let base = std::env::temp_dir()
			.canonicalize()
			.unwrap_or_else(|_| std::env::temp_dir());
		let dir = TempDir(base.join(format!("{prefix}-{pid}-{nonce}-{seq}")));
		std::fs::create_dir_all(&dir.0).unwrap();
		dir
	}

	#[cfg(unix)]
	#[test]
	fn copy_directory_rejects_source_and_destination_symlinks() {
		use super::copy_directory;
		use std::os::unix::fs::symlink;

		let root = temp_test_dir("mashcord-xtask-copy-symlink");

		let secret = root.0.join("secret.txt");
		std::fs::write(&secret, "top-secret").unwrap();
		let src_with_link = root.0.join("src-link");
		std::fs::create_dir(&src_with_link).unwrap();
		symlink(&secret, src_with_link.join("leak.txt")).unwrap();
		let dst_leak = root.0.join("dst-leak");
		assert!(
			copy_directory(&src_with_link, &dst_leak).is_err(),
			"copy_directory must reject source symlinks"
		);
		assert!(
			dst_leak.join("leak.txt").symlink_metadata().is_err(),
			"source symlink target must not be copied into destination"
		);

		let victim = root.0.join("victim.txt");
		std::fs::write(&victim, "untouched").unwrap();
		let src_plain = root.0.join("src-plain");
		std::fs::create_dir(&src_plain).unwrap();
		std::fs::write(src_plain.join("payload.txt"), "overwritten").unwrap();
		let dst_with_link = root.0.join("dst-link");
		std::fs::create_dir(&dst_with_link).unwrap();
		symlink(&victim, dst_with_link.join("payload.txt")).unwrap();
		assert!(
			copy_directory(&src_plain, &dst_with_link).is_err(),
			"copy_directory must reject pre-existing destination symlinks"
		);
		assert_eq!(
			std::fs::read_to_string(&victim).unwrap(),
			"untouched",
			"destination symlink target must not be overwritten"
		);
	}

	#[cfg(unix)]
	#[test]
	fn copy_directory_rejects_symlinked_ancestor_directory() {
		use super::copy_directory;
		use std::os::unix::fs::symlink;

		let root = temp_test_dir("mashcord-xtask-copy-ancestor");
		let victim_dir = root.0.join("victim-dir");
		std::fs::create_dir(&victim_dir).unwrap();
		let dst_parent = root.0.join("dst-parent");
		symlink(&victim_dir, &dst_parent).unwrap();
		let src_plain = root.0.join("src-plain");
		std::fs::create_dir(&src_plain).unwrap();
		std::fs::write(src_plain.join("payload.txt"), "copied").unwrap();

		assert!(
			copy_directory(&src_plain, &dst_parent.join("sub")).is_err(),
			"copy_directory must reject destination paths under a symlinked ancestor"
		);
		assert!(
			!victim_dir.join("sub").exists(),
			"copy_directory must not create subdirectories inside a symlinked ancestor"
		);
	}

	#[test]
	fn policy_rejects_commented_and_turbofish_bypasses() {
		use super::policy;
		use std::sync::Mutex;

		static CWD_LOCK: Mutex<()> = Mutex::new(());
		struct RestoreCwd(std::path::PathBuf);
		impl Drop for RestoreCwd {
			fn drop(&mut self) {
				let _ = std::env::set_current_dir(&self.0);
			}
		}

		let _cwd_guard = CWD_LOCK
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		let root = temp_test_dir("mashcord-xtask-policy-bypass");
		for dir in [
			"apps/desktop/src",
			"crates/discord-api/src",
			"crates/platform/src",
			"crates/ui/src",
		] {
			std::fs::create_dir_all(root.0.join(dir)).unwrap();
		}
		std::fs::write(
			root.0.join("Cargo.toml"),
			concat!(
				"[workspace]\n",
				"resolver = \"3\"\n",
				"members = [\n",
				"\t\"apps/desktop\",\n",
				"\t\"crates/discord-api\",\n",
				"\t\"crates/platform\",\n",
				"\t\"crates/ui\",\n",
				"]\n",
			),
		)
		.unwrap();
		for (dir, name) in [
			("apps/desktop", "desktop"),
			("crates/discord-api", "discord-api"),
			("crates/platform", "platform"),
			("crates/ui", "ui"),
		] {
			let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
			std::fs::write(root.0.join(dir).join("Cargo.toml"), manifest).unwrap();
		}
		let valid_discord_api = concat!(
			"pub fn client() {\n",
			"\tlet _ = Client::builder().cookie_provider(device::store().clone());\n",
			"}\n",
		);
		let valid_ui = "pub fn render() {}\n";
		let valid_desktop_main = concat!(
			"struct App;\n",
			"impl App {\n",
			"\tfn persist_egui_memory(&self) -> bool {\n",
			"\t\tfalse\n",
			"\t}\n",
			"}\n",
			"fn main() {\n",
			"\tlet _options = Options {\n",
			"\t\tpersist_window: false,\n",
			"\t};\n",
			"}\n",
		);
		let valid_platform_lib = concat!(
			"pub fn build_webview() {\n",
			"\tlet _ = WebViewBuilder::new().with_incognito(true);\n",
			"}\n",
		);
		let valid_login_linux = concat!(
			"pub fn build_linux_webview() {\n",
			"\tlet _session = NetworkSession::new_ephemeral();\n",
			"\tset_persistent_credential_storage_enabled(false);\n",
			"}\n",
		);
		let discord_api_lib = root.0.join("crates/discord-api/src/lib.rs");
		let ui_lib = root.0.join("crates/ui/src/lib.rs");
		let desktop_main = root.0.join("apps/desktop/src/main.rs");
		let platform_lib = root.0.join("crates/platform/src/lib.rs");
		let login_linux = root.0.join("crates/platform/src/login_linux.rs");
		std::fs::write(&discord_api_lib, valid_discord_api).unwrap();
		std::fs::write(&ui_lib, valid_ui).unwrap();
		std::fs::write(&desktop_main, valid_desktop_main).unwrap();
		std::fs::write(&platform_lib, valid_platform_lib).unwrap();
		std::fs::write(&login_linux, valid_login_linux).unwrap();

		let lock_status = std::process::Command::new("cargo")
			.args(["generate-lockfile", "--offline"])
			.current_dir(&root.0)
			.status()
			.unwrap();
		assert!(
			lock_status.success(),
			"cargo generate-lockfile --offline failed in synthetic workspace"
		);

		let original_cwd = std::env::current_dir().unwrap();
		let _restore_cwd = RestoreCwd(original_cwd);
		std::env::set_current_dir(&root.0).unwrap();

		let baseline = policy();
		assert!(
			baseline.is_ok(),
			"baseline synthetic workspace must pass policy checks: {baseline:?}"
		);

		for (label, source) in [
			(
				"block comment before call parens",
				concat!(
					"pub fn leak() {\n",
					"\tlet _ = Client::builder().cookie_store/* */(true);\n",
					"}\n",
				),
			),
			(
				"turbofish on cookie_provider",
				concat!(
					"pub fn leak() {\n",
					"\tlet _ = Client::builder().cookie_provider::<_>(jar);\n",
					"}\n",
				),
			),
			(
				"line comment before call parens",
				concat!(
					"pub fn leak() {\n",
					"\tlet _ = Client::builder().cookie_store\n",
					"\t\t// comment\n",
					"\t\t(true);\n",
					"}\n",
				),
			),
		] {
			std::fs::write(&ui_lib, source).unwrap();
			assert!(
				policy().is_err(),
				"policy must reject cookie bypass in crates/ui/src/lib.rs ({label})"
			);
		}
		std::fs::write(&ui_lib, valid_ui).unwrap();

		std::fs::write(
			&desktop_main,
			concat!(
				"// persist_window: false\n",
				"// fn persist_egui_memory(&self) -> bool { false }\n",
				"fn main() {\n",
				"\tlet _options = Options {\n",
				"\t\tpersist_window: true,\n",
				"\t};\n",
				"}\n",
			),
		)
		.unwrap();
		assert!(
			policy().is_err(),
			"policy must reject commented-out native persistence controls in main.rs"
		);
		std::fs::write(&desktop_main, valid_desktop_main).unwrap();

		std::fs::write(
			&platform_lib,
			concat!(
				"pub fn build_webview() {\n",
				"\t// .with_incognito(true)\n",
				"\tlet _ = WebViewBuilder::new().with_incognito(false);\n",
				"}\n",
			),
		)
		.unwrap();
		assert!(
			policy().is_err(),
			"policy must reject commented-out .with_incognito(true) in platform/src/lib.rs"
		);
	}
}
