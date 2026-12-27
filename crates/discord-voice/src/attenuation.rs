//! Lowers the volume of other apps while someone speaks, and puts it back afterwards.
use std::{
	sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
	time::Duration,
};

/// How often new audio sessions are looked for while other apps are lowered.
const REFRESH: Duration = Duration::from_secs(1);
/// Time without speech before the volume comes back, so it does not pump between words.
const RELEASE: Duration = Duration::from_millis(700);

/// Whether this platform can change the volume of other apps.
pub const fn supported() -> bool {
	cfg!(target_os = "windows")
}

/// Dropping it restores every volume.
pub struct Attenuation {
	send: Option<Sender<u8>>,
	thread: Option<std::thread::JoinHandle<()>>,
	percent: u8,
}
impl Attenuation {
	pub fn start() -> Option<Self> {
		if !supported() {
			return None;
		}
		let (send, receive) = channel();
		let thread = std::thread::Builder::new()
			.name("voice-attenuation".into())
			.spawn(move || run(&receive))
			.ok()?;
		Some(Self {
			send: Some(send),
			thread: Some(thread),
			percent: 0,
		})
	}
	/// Lowers other apps by `percent`; zero restores them after a short release.
	pub fn set(&mut self, percent: u8) {
		let percent = percent.min(100);
		if self.percent != percent {
			self.percent = percent;
			if let Some(send) = &self.send {
				let _ = send.send(percent);
			}
		}
	}
}
impl Drop for Attenuation {
	fn drop(&mut self) {
		self.send = None;
		if let Some(thread) = self.thread.take() {
			let _ = thread.join();
		}
	}
}

/// The volume to restore. A volume that is no longer the one set here was changed by the
/// person, and stays.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn restored(original: f32, applied: f32, current: f32) -> Option<f32> {
	((current - applied).abs() < 0.01).then_some(original)
}

fn run(receive: &Receiver<u8>) {
	let mut mixer = system::Mixer::open();
	let mut percent = 0;
	loop {
		let next = if percent == 0 {
			match receive.recv() {
				Ok(next) => next,
				Err(_) => break,
			}
		} else {
			match receive.recv_timeout(REFRESH) {
				Ok(next) => next,
				Err(RecvTimeoutError::Timeout) => percent,
				Err(RecvTimeoutError::Disconnected) => break,
			}
		};
		let next = if next == 0 {
			match receive.recv_timeout(RELEASE) {
				Ok(next) => next,
				Err(RecvTimeoutError::Timeout) => 0,
				Err(RecvTimeoutError::Disconnected) => break,
			}
		} else {
			next
		};
		if let Some(mixer) = &mut mixer {
			if next == 0 {
				mixer.restore();
			} else {
				if next != percent {
					mixer.restore();
				}
				mixer.lower(1.0 - f32::from(next) / 100.0);
			}
		}
		percent = next;
	}
	if let Some(mixer) = &mut mixer {
		mixer.restore();
	}
}

#[cfg(not(target_os = "windows"))]
mod system {
	pub struct Mixer;
	impl Mixer {
		pub fn open() -> Option<Self> {
			None
		}
		pub fn lower(&mut self, _factor: f32) {}
		pub fn restore(&mut self) {}
	}
}
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod system {
	use windows::Win32::{
		Media::Audio::{
			IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
			MMDeviceEnumerator, eMultimedia, eRender,
		},
		System::Com::{
			CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
			CoUninitialize,
		},
	};
	use windows_core::Interface;

	struct Lowered {
		id: Vec<u16>,
		volume: ISimpleAudioVolume,
		original: f32,
		applied: f32,
	}
	pub struct Mixer {
		lowered: Vec<Lowered>,
	}
	impl Mixer {
		pub fn open() -> Option<Self> {
			// SAFETY: Balanced by `CoUninitialize` in `Drop`, on this same thread.
			unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
				.ok()
				.ok()?;
			Some(Self {
				lowered: Vec::new(),
			})
		}
		/// Lowers sessions that are not lowered yet; failures leave an app as it is.
		pub fn lower(&mut self, factor: f32) {
			let _ = self.lower_sessions(factor);
		}
		fn lower_sessions(&mut self, factor: f32) -> windows_core::Result<()> {
			let own = std::process::id();
			// SAFETY: Every interface is owned and used only on this COM-initialized thread.
			unsafe {
				let devices: IMMDeviceEnumerator =
					CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
				let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
				let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
				let sessions = manager.GetSessionEnumerator()?;
				for index in 0..sessions.GetCount()? {
					let Ok(session) = sessions
						.GetSession(index)
						.and_then(|session| session.cast::<IAudioSessionControl2>())
					else {
						continue;
					};
					// Process 0 is the shared system-sounds session.
					if session
						.GetProcessId()
						.map_or(true, |id| id == own || id == 0)
					{
						continue;
					}
					let Ok(name) = session.GetSessionInstanceIdentifier() else {
						continue;
					};
					let id = name.as_wide().to_vec();
					CoTaskMemFree(Some(name.0.cast()));
					if self.lowered.iter().any(|lowered| lowered.id == id) {
						continue;
					}
					let Ok(volume) = session.cast::<ISimpleAudioVolume>() else {
						continue;
					};
					let Ok(original) = volume.GetMasterVolume() else {
						continue;
					};
					let applied = (original * factor).clamp(0.0, 1.0);
					if volume.SetMasterVolume(applied, std::ptr::null()).is_ok() {
						self.lowered.push(Lowered {
							id,
							volume,
							original,
							applied,
						});
					}
				}
			}
			Ok(())
		}
		pub fn restore(&mut self) {
			for lowered in self.lowered.drain(..) {
				// SAFETY: The interface is owned by this thread's COM apartment.
				unsafe {
					if let Ok(current) = lowered.volume.GetMasterVolume()
						&& let Some(volume) =
							super::restored(lowered.original, lowered.applied, current)
					{
						let _ = lowered.volume.SetMasterVolume(volume, std::ptr::null());
					}
				}
			}
		}
	}
	impl Drop for Mixer {
		fn drop(&mut self) {
			self.restore();
			// SAFETY: Balances `CoInitializeEx` in `open` with no live interface left.
			unsafe { CoUninitialize() };
		}
	}
}

#[cfg(test)]
mod tests {
	use super::restored;

	#[test]
	fn a_volume_changed_by_the_person_is_kept() {
		assert_eq!(restored(0.8, 0.4, 0.4), Some(0.8));
		assert_eq!(restored(0.8, 0.4, 0.6), None);
	}
}
