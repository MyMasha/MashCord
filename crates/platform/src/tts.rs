//! Cross-platform, non-blocking, safe-Rust text-to-speech using native OS speech commands.
//! Text is always passed via stdin (never interpolated into a shell or command line).

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

/// Maximum UTF-8 scalar values spoken in one utterance.
pub const MAX_TTS_CHARS: usize = 2000;
/// Minimum speech rate percentage accepted by [`speak`].
pub const MIN_RATE_PERCENT: u8 = 50;
/// Maximum speech rate percentage accepted by [`speak`].
pub const MAX_RATE_PERCENT: u8 = 200;

static ACTIVE: Mutex<Option<Child>> = Mutex::new(None);

/// Clamps a caller-supplied speech rate percentage into `50..=200`.
pub fn clamp_rate(rate_percent: u8) -> u8 {
	rate_percent.clamp(MIN_RATE_PERCENT, MAX_RATE_PERCENT)
}

/// Maps `50..=200` percent to Windows SAPI5 `SpeechSynthesizer.Rate` (`-10..=10`, `0` at 100%).
pub fn windows_sapi_rate(rate_percent: u8) -> i32 {
	let clamped = i32::from(clamp_rate(rate_percent));
	if clamped <= 100 {
		((clamped - 100) * 10 / 50).clamp(-10, 0)
	} else {
		((clamped - 100) * 10 / 100).clamp(0, 10)
	}
}

/// Maps `50..=200` percent to words-per-minute (`90..=360`, `180` at 100%) for macOS `say` / `espeak`.
pub fn wpm_rate(rate_percent: u8) -> u32 {
	(u32::from(clamp_rate(rate_percent)) * 180) / 100
}

/// Maps `50..=200` percent to Speech Dispatcher `spd-say -r` (`-50..=100`, `0` at 100%).
pub fn spd_rate(rate_percent: u8) -> i32 {
	let clamped = i32::from(clamp_rate(rate_percent));
	(clamped - 100).clamp(-100, 100)
}

/// Truncates `text` to at most [`MAX_TTS_CHARS`] characters on a UTF-8 boundary and trims whitespace.
pub fn sanitize_text(text: &str) -> &str {
	let trimmed = text.trim();
	match trimmed.char_indices().nth(MAX_TTS_CHARS) {
		Some((byte_idx, _)) => &trimmed[..byte_idx],
		None => trimmed,
	}
}

/// Stops any utterance currently being spoken.
pub fn stop() {
	if let Ok(mut guard) = ACTIVE.lock()
		&& let Some(mut child) = guard.take()
	{
		let _ = child.kill();
		let _ = child.wait();
	}
}

/// Speaks `text` asynchronously at `rate_percent` (clamped to `50..=200`).
/// Stops any prior utterance first. Returns immediately without blocking the UI thread.
pub fn speak(text: &str, rate_percent: u8) {
	let clean = sanitize_text(text);
	if clean.is_empty() {
		return;
	}
	let utterance = clean.replace('\0', " ");
	let rate = clamp_rate(rate_percent);
	let _ = std::thread::Builder::new()
		.name("mashcord-tts".into())
		.spawn(move || speak_blocking(&utterance, rate));
}

fn speak_blocking(text: &str, rate_percent: u8) {
	stop();
	let Some(mut child) = spawn_tts(text, rate_percent) else {
		return;
	};
	if let Some(mut stdin) = child.stdin.take() {
		let _ = stdin.write_all(text.as_bytes());
		let _ = stdin.flush();
	}
	let pid = child.id();
	if let Ok(mut guard) = ACTIVE.lock() {
		*guard = Some(child);
	} else {
		let _ = child.kill();
		let _ = child.wait();
		return;
	}
	// Wait outside the lock so `stop()` can kill the running process immediately.
	// Take the child back only if it is still ours.
	loop {
		std::thread::sleep(std::time::Duration::from_millis(40));
		let Ok(mut guard) = ACTIVE.lock() else {
			break;
		};
		match guard.as_mut() {
			Some(active) if active.id() == pid => match active.try_wait() {
				Ok(Some(_)) | Err(_) => {
					let _ = guard.take();
					break;
				}
				Ok(None) => {}
			},
			_ => break,
		}
	}
}

#[cfg(target_os = "windows")]
fn spawn_tts(_text: &str, rate_percent: u8) -> Option<Child> {
	use std::os::windows::process::CommandExt;
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;
	const SCRIPT: &str = concat!(
		"[Console]::InputEncoding = [System.Text.Encoding]::UTF8; ",
		"$t = [Console]::In.ReadToEnd(); ",
		"Add-Type -AssemblyName System.Speech; ",
		"$s = New-Object System.Speech.Synthesis.SpeechSynthesizer; ",
		"$r = 0; [void][int]::TryParse($env:MASHCORD_TTS_RATE, [ref]$r); ",
		"$s.Rate = [Math]::Max(-10, [Math]::Min(10, $r)); ",
		"$s.Speak($t)",
	);
	Command::new("powershell.exe")
		.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
		.env(
			"MASHCORD_TTS_RATE",
			windows_sapi_rate(rate_percent).to_string(),
		)
		.stdin(Stdio::piped())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.creation_flags(CREATE_NO_WINDOW)
		.spawn()
		.ok()
}

#[cfg(target_os = "macos")]
fn spawn_tts(_text: &str, rate_percent: u8) -> Option<Child> {
	Command::new("/usr/bin/say")
		.args(["-r", &wpm_rate(rate_percent).to_string(), "-f", "-"])
		.stdin(Stdio::piped())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.spawn()
		.ok()
}

#[cfg(target_os = "linux")]
fn spawn_tts(_text: &str, rate_percent: u8) -> Option<Child> {
	let spd = spd_rate(rate_percent).to_string();
	let wpm = wpm_rate(rate_percent).to_string();
	let attempts: [(&str, &[&str]); 3] = [
		("spd-say", &["-w", "-r", &spd, "-e"]),
		("espeak-ng", &["--stdin", "-s", &wpm]),
		("espeak", &["--stdin", "-s", &wpm]),
	];
	for (bin, args) in attempts {
		if let Ok(child) = Command::new(bin)
			.args(args)
			.stdin(Stdio::piped())
			.stdout(Stdio::null())
			.stderr(Stdio::null())
			.spawn()
		{
			return Some(child);
		}
	}
	None
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn spawn_tts(_text: &str, _rate_percent: u8) -> Option<Child> {
	None
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn rate_clamping_and_platform_mappings_are_bounded() {
		assert_eq!(clamp_rate(0), 50);
		assert_eq!(clamp_rate(49), 50);
		assert_eq!(clamp_rate(100), 100);
		assert_eq!(clamp_rate(255), 200);

		assert_eq!(windows_sapi_rate(0), -10);
		assert_eq!(windows_sapi_rate(50), -10);
		assert_eq!(windows_sapi_rate(100), 0);
		assert_eq!(windows_sapi_rate(150), 5);
		assert_eq!(windows_sapi_rate(200), 10);
		assert_eq!(windows_sapi_rate(255), 10);

		assert_eq!(wpm_rate(50), 90);
		assert_eq!(wpm_rate(100), 180);
		assert_eq!(wpm_rate(200), 360);

		assert_eq!(spd_rate(50), -50);
		assert_eq!(spd_rate(100), 0);
		assert_eq!(spd_rate(200), 100);
	}

	#[test]
	fn sanitize_text_trims_and_bounds_on_utf8_boundary() {
		assert_eq!(sanitize_text("   "), "");
		assert_eq!(sanitize_text("  hello world  "), "hello world");
		let long_utf8 = "é".repeat(MAX_TTS_CHARS + 50);
		let sanitized = sanitize_text(&long_utf8);
		assert_eq!(sanitized.chars().count(), MAX_TTS_CHARS);
		assert!(sanitized.is_char_boundary(sanitized.len()));
	}
}
