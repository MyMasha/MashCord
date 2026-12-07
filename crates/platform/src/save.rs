//! Native destination selection; never interprets an attachment name as a path.
use std::{path::PathBuf, sync::Arc};

/// Explicit local extension import; selection grants no plugin capabilities.
pub fn extension_source(
	parent: Arc<winit::window::Window>,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Import MashCord / BetterDiscord / Vencord / Equicord extension")
		.add_filter(
			"MashCord, BetterDiscord, Vencord & Equicord",
			&["mashcord-extension", "json", "css", "js", "ts", "tsx"],
		)
		.pick_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

pub fn icon_source(
	parent: Arc<winit::window::Window>,
	title: &'static str,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title(title)
		.add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp"])
		.pick_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

pub fn theme_background_source(
	parent: Arc<winit::window::Window>,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Choose theme background")
		.add_filter("Static images", &["png", "jpg", "jpeg"])
		.pick_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

pub fn theme_cover_source(
	parent: Arc<winit::window::Window>,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Choose theme card cover")
		.add_filter("Static images", &["png", "jpg", "jpeg"])
		.pick_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

pub fn theme_destination(
	parent: Arc<winit::window::Window>,
	filename: &str,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Export MashCord theme")
		.set_file_name(safe_filename(filename))
		.add_filter("MashCord theme", &["mashcord-extension"])
		.save_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

/// Native file picker for importing a `.theme.css` or `.css` stylesheet into Custom CSS.
pub fn css_theme_source(
	parent: Arc<winit::window::Window>,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Import .theme.css stylesheet")
		.add_filter("CSS themes", &["css"])
		.pick_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

/// Native save dialog for exporting Custom CSS as a `.theme.css` stylesheet.
pub fn css_theme_destination(
	parent: Arc<winit::window::Window>,
	filename: &str,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Export .theme.css stylesheet")
		.set_file_name(safe_filename(filename))
		.add_filter("CSS theme", &["css"])
		.save_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

/// Native save dialog for exporting loaded conversation messages as Markdown or JSON.
pub fn chat_export_destination(
	parent: Arc<winit::window::Window>,
	filename: &str,
	markdown: bool,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Export loaded conversation")
		.set_file_name(safe_filename(filename));
	let dialog = if markdown {
		dialog.add_filter("Markdown", &["md"])
	} else {
		dialog.add_filter("JSON", &["json"])
	}
	.save_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

pub fn emoji_sources(
	parent: Arc<winit::window::Window>,
) -> impl std::future::Future<Output = Option<Vec<PathBuf>>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Choose emoji images")
		.add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp"])
		.pick_files();
	async move {
		let files = dialog.await?;
		drop(parent);
		// Keep one excess entry so the caller can report the selection limit.
		Some(
			files
				.into_iter()
				.take(11)
				.map(|file| file.path().to_owned())
				.collect(),
		)
	}
}

pub fn attachment_source(
	parent: Arc<winit::window::Window>,
) -> impl std::future::Future<Output = Option<Vec<PathBuf>>> + Send + 'static {
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Choose attachments")
		.pick_files();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(
			file.into_iter()
				.map(|file| file.path().to_owned())
				.collect(),
		)
	}
}

pub fn attachment_destination(
	parent: Arc<winit::window::Window>,
	filename: &str,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let filename = safe_filename(filename);
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Save attachment");
	// Windows hides known extensions in the name box and only restores them from a
	// default extension, which rfd derives from the first filter.
	#[cfg(target_os = "windows")]
	let dialog = match attachment_extension(&filename) {
		Some(extension) => dialog
			.add_filter(
				format!("{} file", extension.to_ascii_uppercase()),
				&[extension],
			)
			.add_filter("All files", &["*"]),
		None => dialog,
	};
	let dialog = dialog.set_file_name(filename).save_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

/// A save dialog for one text file the owner attaches to a bug report.
pub fn text_destination(
	parent: Arc<winit::window::Window>,
	filename: &str,
) -> impl std::future::Future<Output = Option<PathBuf>> + Send + 'static {
	let filename = safe_filename(filename);
	let dialog = rfd::AsyncFileDialog::new()
		.set_parent(parent.as_ref())
		.set_title("Save diagnostics")
		.add_filter("Text file", &["txt"])
		.add_filter("All files", &["*"])
		.set_file_name(filename)
		.save_file();
	async move {
		let file = dialog.await?;
		drop(parent);
		Some(file.path().to_owned())
	}
}

/// Publish a completed sibling file without replacing a concurrently created destination.
/// Native exclusive rename also works on volumes that do not support hard links.
#[allow(unsafe_code)]
pub fn publish_new(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
	#[cfg(any(target_os = "macos", target_os = "linux"))]
	{
		use std::{ffi::CString, os::unix::ffi::OsStrExt};
		let source = CString::new(source.as_os_str().as_bytes())?;
		let destination = CString::new(destination.as_os_str().as_bytes())?;
		#[cfg(target_os = "macos")]
		unsafe extern "C" {
			fn renamex_np(
				from: *const std::ffi::c_char,
				to: *const std::ffi::c_char,
				flags: u32,
			) -> i32;
		}
		#[cfg(target_os = "linux")]
		unsafe extern "C" {
			fn renameat2(
				from_fd: i32,
				from: *const std::ffi::c_char,
				to_fd: i32,
				to: *const std::ffi::c_char,
				flags: u32,
			) -> i32;
		}
		// SAFETY: both pointers are valid NUL-terminated paths for the call.
		#[cfg(target_os = "macos")]
		let result = unsafe { renamex_np(source.as_ptr(), destination.as_ptr(), 4) }; // RENAME_EXCL
		#[cfg(target_os = "linux")]
		let result = unsafe { renameat2(-100, source.as_ptr(), -100, destination.as_ptr(), 1) }; // AT_FDCWD, RENAME_NOREPLACE
		if result == 0 {
			Ok(())
		} else {
			Err(std::io::Error::last_os_error())
		}
	}
	#[cfg(target_os = "windows")]
	{
		use std::os::windows::ffi::OsStrExt;
		let path = |path: &std::path::Path| -> std::io::Result<Vec<u16>> {
			let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
			if value.contains(&0) {
				return Err(std::io::ErrorKind::InvalidInput.into());
			}
			value.push(0);
			Ok(value)
		};
		let source = path(source)?;
		let destination = path(destination)?;
		#[link(name = "kernel32")]
		unsafe extern "system" {
			fn MoveFileW(from: *const u16, to: *const u16) -> i32;
		}
		// SAFETY: both paths are valid NUL-terminated UTF-16 buffers. MoveFileW refuses replacement.
		if unsafe { MoveFileW(source.as_ptr(), destination.as_ptr()) } != 0 {
			Ok(())
		} else {
			Err(std::io::Error::last_os_error())
		}
	}
	#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
	{
		std::fs::hard_link(source, destination)?;
		let _ = std::fs::remove_file(source);
		Ok(())
	}
}

/// Short alphanumeric extension of a sanitized attachment name, if it has one.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn attachment_extension(filename: &str) -> Option<&str> {
	let (stem, extension) = filename.rsplit_once('.')?;
	(!stem.is_empty()
		&& (1..=16).contains(&extension.len())
		&& extension.bytes().all(|byte| byte.is_ascii_alphanumeric()))
	.then_some(extension)
}

fn is_safe_filename_char(c: char) -> bool {
	!c.is_control()
		&& !matches!(
			c,
			'/' | '\\'
				| ':' | '<' | '>' | '"' | '|' | '?' | '*'
				| '\u{061C}' | '\u{200E}' | '\u{200F}'
				| '\u{202A}'..='\u{202E}'
				| '\u{2066}'..='\u{2069}'
		)
}

fn truncate_filename(value: &str, max_chars: usize, max_bytes: usize) -> &str {
	let mut end = 0;
	for (count, (index, ch)) in value.char_indices().enumerate() {
		let next = index + ch.len_utf8();
		if count >= max_chars || next > max_bytes {
			break;
		}
		end = next;
	}
	&value[..end]
}

fn is_windows_reserved_stem(name: &str) -> bool {
	let stem = name
		.split('.')
		.next()
		.unwrap_or("")
		.trim_end_matches(' ')
		.to_ascii_uppercase();
	matches!(
		stem.as_str(),
		"CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
	) || stem
		.strip_prefix("COM")
		.or_else(|| stem.strip_prefix("LPT"))
		.is_some_and(|suffix| {
			matches!(suffix.as_bytes(), [b'0'..=b'9']) || matches!(suffix, "¹" | "²" | "³")
		})
}

pub fn safe_filename(filename: &str) -> String {
	const MAX_CHARS: usize = 120;
	const MAX_BYTES: usize = 255;

	let mut filtered_prefix = String::new();
	let mut truncated = false;
	for (prefix_chars, c) in filename
		.chars()
		.filter(|&c| is_safe_filename_char(c))
		.enumerate()
	{
		if prefix_chars >= MAX_CHARS || filtered_prefix.len() + c.len_utf8() > MAX_BYTES {
			truncated = true;
			break;
		}
		filtered_prefix.push(c);
	}

	let trimmed_prefix = filtered_prefix.trim_matches(['.', ' ']);
	if trimmed_prefix.is_empty() {
		return "attachment".into();
	}

	let needs_prefix = is_windows_reserved_stem(trimmed_prefix);
	let max_bytes = if needs_prefix {
		MAX_BYTES - 1
	} else {
		MAX_BYTES
	};
	let max_chars = if needs_prefix {
		MAX_CHARS - 1
	} else {
		MAX_CHARS
	};

	let mut name = if !truncated
		&& trimmed_prefix.chars().count() <= max_chars
		&& trimmed_prefix.len() <= max_bytes
	{
		trimmed_prefix.to_owned()
	} else {
		let extension = filename
			.rsplit_once('.')
			.filter(|(_, ext)| !ext.contains(['/', '\\']))
			.and_then(|(_, ext)| {
				let mut candidate = String::with_capacity(16);
				let mut trailing_trim = false;
				for c in ext.chars().filter(|&c| is_safe_filename_char(c)) {
					if matches!(c, '.' | ' ') {
						trailing_trim = true;
					} else if trailing_trim || !c.is_ascii_alphanumeric() || candidate.len() >= 16 {
						return None;
					} else {
						candidate.push(c);
					}
				}
				(!candidate.is_empty()).then_some(candidate)
			});
		// Neutralize interior dots when truncating without a valid extension so an
		// interior `.exe`/`.bat`/`.lnk` fragment cannot become the final extension.
		let fallback_without_extension = || {
			truncate_filename(trimmed_prefix, max_chars, max_bytes)
				.trim_end_matches(['.', ' '])
				.replace('.', "_")
		};
		if let Some(ext) = extension {
			let dot_ext_len = 1 + ext.len();
			let stem_max_chars = max_chars.saturating_sub(dot_ext_len);
			let stem_max_bytes = max_bytes.saturating_sub(dot_ext_len);
			let stem = truncate_filename(trimmed_prefix, stem_max_chars, stem_max_bytes)
				.trim_end_matches(['.', ' ']);
			if stem.is_empty() {
				fallback_without_extension()
			} else {
				format!("{stem}.{ext}")
			}
		} else {
			fallback_without_extension()
		}
	};

	if name.is_empty() {
		return "attachment".into();
	}
	if is_windows_reserved_stem(&name) {
		if name.len() >= MAX_BYTES {
			name = truncate_filename(&name, MAX_CHARS - 1, MAX_BYTES - 1)
				.trim_end_matches(['.', ' '])
				.to_owned();
		}
		if name.is_empty() {
			return "attachment".into();
		}
		format!("_{name}")
	} else {
		name
	}
}

#[cfg(test)]
mod tests {
	#[test]
	fn completed_files_publish_without_clobbering() {
		let mut random = [0_u8; 16];
		getrandom::fill(&mut random).unwrap();
		let root = std::env::temp_dir().join(format!("mashcord-save-{random:02x?}"));
		std::fs::create_dir(&root).unwrap();
		let source = root.join("partial");
		let destination = root.join("attachment");
		std::fs::write(&source, b"complete").unwrap();
		super::publish_new(&source, &destination).unwrap();
		assert_eq!(std::fs::read(&destination).unwrap(), b"complete");
		std::fs::write(&source, b"replacement").unwrap();
		assert!(super::publish_new(&source, &destination).is_err());
		assert_eq!(std::fs::read(&destination).unwrap(), b"complete");
		std::fs::remove_dir_all(root).unwrap();

		{
			for name in [
				"../../",
				"C:\\private\\file.png",
				"CON.png",
				"../NUL",
				"\0\n",
				"...",
			] {
				let safe = super::safe_filename(name);
				assert!(!safe.is_empty() && !safe.contains(['/', '\\', ':', '\0', '\n']));
				assert!(!matches!(safe.as_str(), "." | ".." | "CON.png" | "NUL"));
			}
			assert_eq!(super::safe_filename("photo.png"), "photo.png");
			assert_eq!(super::safe_filename("report.pdf"), "report.pdf");
			assert_eq!(super::safe_filename("archive.bin"), "archive.bin");
			assert_eq!(super::safe_filename("..."), "attachment");
			assert_eq!(super::attachment_extension("example.mp4"), Some("mp4"));
			assert_eq!(super::attachment_extension("clip.final.MOV"), Some("MOV"));
			for name in ["example", ".mp4", "archive.tar gz", "notes."] {
				assert_eq!(super::attachment_extension(name), None);
			}
			for prefix in ["COM", "LPT", "com", "lpt"] {
				for digit in ["1", "9", "¹", "²", "³"] {
					let name = format!("{prefix}{digit}.png");
					assert_eq!(super::safe_filename(&name), format!("_{name}"));
				}
			}
			for name in ["COM10.png", "LPT12.png", "COM¹photo.png", "COM⁴.png"] {
				assert_eq!(super::safe_filename(name), name);
			}
			for name in ["CON .png", "NUL   .txt", "COM1 .png", "LPT² .bin"] {
				assert_eq!(super::safe_filename(name), format!("_{name}"));
			}
			assert_eq!(
				super::safe_filename("invoice_\u{202E}gnp.exe"),
				"invoice_gnp.exe"
			);
		}
	}

	#[test]
	fn safe_filename_bounds_utf8_bytes_and_prefixes_console_devices() {
		let emoji = super::safe_filename(&"😀".repeat(120));
		assert!(!emoji.is_empty() && emoji.len() <= 255);
		let cjk = super::safe_filename(&"界".repeat(100));
		assert!(!cjk.is_empty() && cjk.len() <= 255);
		for name in ["CONIN$", "CONOUT$", "conin$.txt", "CONOUT$ .png"] {
			assert_eq!(super::safe_filename(name), format!("_{name}"));
		}
	}

	#[test]
	fn safe_filename_does_not_fabricate_executable_extension_from_truncated_tail() {
		let spoofed = format!("{}.exe{}txt", "a".repeat(120), " ".repeat(15));
		assert!(!super::safe_filename(&spoofed).ends_with(".exe"));
		for (ext, trailing) in [("bat", "png"), ("lnk", "pdf")] {
			let spoofed = format!("{}.{ext}{}{trailing}", "a".repeat(120), " ".repeat(15));
			let safe = super::safe_filename(&spoofed);
			assert!(
				!safe.ends_with(&format!(".{ext}")),
				"safe_filename fabricated .{ext} from truncated tail: {safe}"
			);
		}
	}

	#[test]
	fn safe_filename_does_not_fabricate_extension_when_truncated_without_valid_extension() {
		let cases = [
			(
				format!("{}.exe{}txt", "a".repeat(116), " ".repeat(15)),
				".exe",
			),
			(
				format!("{}.exe{}txt", "a".repeat(100), " ".repeat(20)),
				".exe",
			),
			(
				format!("{}invoice.exe{}txt", ".".repeat(100), " ".repeat(20)),
				".exe",
			),
			(
				format!("{}.bat{}png", "a".repeat(100), " ".repeat(20)),
				".bat",
			),
			(
				format!("{}.lnk{}pdf", "a".repeat(100), " ".repeat(20)),
				".lnk",
			),
			(format!("{}.exe.tar gz", "a".repeat(116)), ".exe"),
		];
		for (input, forbidden_ext) in cases {
			let safe = super::safe_filename(&input);
			assert!(
				!safe.is_empty() && safe.len() <= 255 && safe.chars().count() <= 120,
				"safe_filename returned out-of-bounds name: {safe}"
			);
			assert!(
				!safe.ends_with(forbidden_ext),
				"safe_filename fabricated {forbidden_ext} from truncated input: {safe}"
			);
			assert_eq!(
				super::attachment_extension(&safe),
				None,
				"safe_filename unexpectedly exposed an extension: {safe}"
			);
		}
	}
}
