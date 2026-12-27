//! Process-wide media options from Voice & Video settings. They apply to the next encoder,
//! decoder or call that is opened.
use std::sync::atomic::{AtomicBool, Ordering};

static HARDWARE_VIDEO: AtomicBool = AtomicBool::new(true);
static VOICE_PRIORITY: AtomicBool = AtomicBool::new(false);

/// Allows GPU video encoding and decoding; off means the software codec.
pub fn set_hardware_video(enabled: bool) {
	HARDWARE_VIDEO.store(enabled, Ordering::Relaxed);
}
/// Marks outgoing voice packets as voice traffic for the network.
pub fn set_voice_priority(enabled: bool) {
	VOICE_PRIORITY.store(enabled, Ordering::Relaxed);
}
pub(crate) fn hardware_video() -> bool {
	HARDWARE_VIDEO.load(Ordering::Relaxed)
}

/// Keeps the voice priority of one socket for as long as it lives.
#[cfg(target_os = "windows")]
pub(crate) struct Priority(windows::Win32::Foundation::HANDLE);
#[cfg(target_os = "windows")]
// SAFETY: A qWAVE handle is process-wide and may be closed from any thread.
#[allow(unsafe_code)]
unsafe impl Send for Priority {}
#[cfg(target_os = "windows")]
impl Priority {
	/// `None` when the option is off or Windows refuses it; the call works the same without.
	#[allow(unsafe_code)]
	pub fn apply(socket: &tokio::net::UdpSocket) -> Option<Self> {
		use std::os::windows::io::AsRawSocket;
		use windows::Win32::{
			Foundation::HANDLE,
			NetworkManagement::QoS::{
				QOS_NON_ADAPTIVE_FLOW, QOS_VERSION, QOSAddSocketToFlow, QOSCreateHandle,
				QOSTrafficTypeVoice,
			},
			Networking::WinSock::SOCKET,
		};
		if !VOICE_PRIORITY.load(Ordering::Relaxed) {
			return None;
		}
		let version = QOS_VERSION {
			MajorVersion: 1,
			MinorVersion: 0,
		};
		let mut handle = HANDLE::default();
		// SAFETY: Both pointers are valid for this call.
		unsafe { QOSCreateHandle(&raw const version, &raw mut handle) }
			.ok()
			.ok()?;
		let priority = Self(handle);
		let mut flow = 0;
		// SAFETY: The handle is live and the socket is connected, so no address is needed.
		unsafe {
			QOSAddSocketToFlow(
				handle,
				SOCKET(socket.as_raw_socket() as usize),
				None,
				QOSTrafficTypeVoice,
				Some(QOS_NON_ADAPTIVE_FLOW),
				&raw mut flow,
			)
		}
		.ok()
		.ok()?;
		Some(priority)
	}
}
#[cfg(target_os = "windows")]
impl Drop for Priority {
	#[allow(unsafe_code)]
	fn drop(&mut self) {
		// SAFETY: The handle was created by `apply` and is closed once.
		let _ = unsafe { windows::Win32::NetworkManagement::QoS::QOSCloseHandle(self.0) };
	}
}

#[cfg(not(target_os = "windows"))]
pub(crate) struct Priority;
#[cfg(not(target_os = "windows"))]
impl Priority {
	#[cfg_attr(target_os = "linux", allow(unsafe_code))]
	pub fn apply(socket: &tokio::net::UdpSocket) -> Option<Self> {
		if !VOICE_PRIORITY.load(Ordering::Relaxed) {
			return None;
		}
		#[cfg(target_os = "linux")]
		{
			use std::os::unix::io::AsRawFd;
			// DSCP "expedited forwarding", the class for voice.
			let class: libc::c_int = 0xb8;
			// SAFETY: The descriptor is live and `class` is a valid `c_int` of the given length.
			unsafe {
				libc::setsockopt(
					socket.as_raw_fd(),
					libc::IPPROTO_IP,
					libc::IP_TOS,
					(&raw const class).cast(),
					std::mem::size_of::<libc::c_int>() as libc::socklen_t,
				);
			}
		}
		#[cfg(not(target_os = "linux"))]
		let _ = socket;
		Some(Self)
	}
}
