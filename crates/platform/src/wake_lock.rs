#![forbid(unsafe_code)]
//! Screen and system sleep inhibition while a voice call or stream is active.
//!
//! Uses only safe OS integrations (no `unsafe`):
//! - Linux: D-Bus `org.freedesktop.ScreenSaver.Inhibit` / `UnInhibit` (falling back to
//!   `org.freedesktop.PowerManagement.Inhibit`, or a quiet no-op if D-Bus is unavailable),
//!   executed off the UI thread so D-Bus I/O never stalls rendering.
//! - macOS: `caffeinate -di -w <pid>` child guard bound to this process ID and reaped on drop.
//! - Windows / other platforms: safe no-op stub (locked workspace `windows` features omit
//!   `Win32_System_Power` and workspace policy avoids unsafe FFI bindings here).

/// Maximum length of the human-readable inhibition reason sent to OS services.
const MAX_REASON_CHARS: usize = 128;

/// RAII guard that inhibits display/system sleep while alive and releases on drop.
pub struct WakeLock {
	inner: Option<WakeLockInner>,
}

impl std::fmt::Debug for WakeLock {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("WakeLock")
			.field("held", &self.inner.is_some())
			.finish()
	}
}

impl WakeLock {
	/// Acquire a screen wake lock for `reason` (for example, `"Active voice or stream session"`).
	///
	/// Always succeeds and degrades gracefully to a no-op if the platform service is unavailable.
	pub fn acquire(reason: &str) -> Self {
		let reason = sanitize_reason(reason);
		Self {
			inner: WakeLockInner::acquire(reason),
		}
	}

	/// Explicitly release the wake lock before the guard leaves scope.
	pub fn release(mut self) {
		self.release_inner();
	}

	fn release_inner(&mut self) {
		if let Some(inner) = self.inner.take() {
			inner.release();
		}
	}
}

impl Drop for WakeLock {
	fn drop(&mut self) {
		self.release_inner();
	}
}

fn sanitize_reason(reason: &str) -> String {
	let trimmed: String = reason
		.trim()
		.chars()
		.filter(|ch| !ch.is_control())
		.take(MAX_REASON_CHARS)
		.collect();
	if trimmed.is_empty() {
		"Active voice or stream session".to_owned()
	} else {
		trimmed
	}
}

#[cfg(target_os = "linux")]
struct WakeLockInner {
	/// Dropping this sender unblocks the background thread to call `UnInhibit` and exit.
	stop: Option<std::sync::mpsc::SyncSender<()>>,
	#[cfg(test)]
	worker: Option<std::thread::JoinHandle<()>>,
}

#[cfg(target_os = "linux")]
impl WakeLockInner {
	fn acquire(reason: String) -> Option<Self> {
		let (stop_tx, stop_rx) = std::sync::mpsc::sync_channel::<()>(1);
		let handle = std::thread::Builder::new()
			.name("mashcord-wake-lock".into())
			.spawn(move || linux_inhibit_worker(reason, stop_rx))
			.ok()?;
		#[cfg(not(test))]
		let _ = handle;
		Some(Self {
			stop: Some(stop_tx),
			#[cfg(test)]
			worker: Some(handle),
		})
	}

	fn release(mut self) {
		// Drop the channel so the worker wakes immediately, calls UnInhibit, and exits.
		drop(self.stop.take());
		#[cfg(test)]
		if let Some(handle) = self.worker.take() {
			let _ = handle.join();
		}
	}
}

#[cfg(target_os = "linux")]
fn linux_inhibit_worker(reason: String, stop_rx: std::sync::mpsc::Receiver<()>) {
	const SERVICES: [(&str, &str, &str); 2] = [
		(
			"org.freedesktop.ScreenSaver",
			"/org/freedesktop/ScreenSaver",
			"org.freedesktop.ScreenSaver",
		),
		(
			"org.freedesktop.PowerManagement.Inhibit",
			"/org/freedesktop/PowerManagement/Inhibit",
			"org.freedesktop.PowerManagement.Inhibit",
		),
	];

	let Ok(bus) = zbus::blocking::connection::Builder::session().and_then(|builder| {
		builder
			.method_timeout(std::time::Duration::from_secs(2))
			.build()
	}) else {
		return;
	};

	let mut active: Option<((&str, &str, &str), u32)> = None;
	for service in SERVICES {
		let (dest, path, iface) = service;
		let reply = bus.call_method(
			Some(dest),
			path,
			Some(iface),
			"Inhibit",
			&("MashCord", reason.as_str()),
		);
		if let Ok(reply) = reply
			&& let Ok(cookie) = reply.body().deserialize::<u32>()
		{
			active = Some((service, cookie));
			break;
		}
	}

	let Some(((dest, path, iface), cookie)) = active else {
		return;
	};

	// Park with zero CPU until the guard is dropped.
	let _ = stop_rx.recv();

	let _ = bus.call_method(Some(dest), path, Some(iface), "UnInhibit", &(cookie,));
}

#[cfg(target_os = "macos")]
struct WakeLockInner {
	child: std::process::Child,
}

#[cfg(target_os = "macos")]
impl WakeLockInner {
	fn acquire(_reason: String) -> Option<Self> {
		use std::process::{Command, Stdio};
		let pid = std::process::id().to_string();
		let child = Command::new("caffeinate")
			.args(["-di", "-w", &pid])
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::null())
			.spawn()
			.ok()?;
		Some(Self { child })
	}

	fn release(mut self) {
		let _ = self.child.kill();
		let _ = self.child.wait();
	}
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
struct WakeLockInner;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
impl WakeLockInner {
	fn acquire(_reason: String) -> Option<Self> {
		Some(Self)
	}

	fn release(self) {}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn sanitize_reason_bounds_length_and_strips_control_chars() {
		assert_eq!(
			sanitize_reason("   \n\t "),
			"Active voice or stream session"
		);
		let long = format!("Watch\x07\n{}", "a".repeat(MAX_REASON_CHARS * 2));
		let sanitized = sanitize_reason(&long);
		assert_eq!(sanitized.chars().count(), MAX_REASON_CHARS);
		assert!(!sanitized.chars().any(char::is_control));
	}

	#[test]
	fn wake_lock_acquire_and_drop_cleans_up_without_panic() {
		let lock = WakeLock::acquire("Watching stream in MashCord");
		lock.release();

		let second = WakeLock::acquire("");
		drop(second);
	}
}
