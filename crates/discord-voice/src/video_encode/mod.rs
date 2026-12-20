//! Platform hardware H.264 encoders shared by screen sharing and the camera,
//! plus the shared Linux GStreamer integer property helper.
//!
//! Media Foundation on Windows (with zero-copy D3D11 VideoProcessor BGRA->NV12 surface input
//! for screen sharing and pooled CPU NV12 fallback for camera/non-D3D11 drivers) and
//! VideoToolbox on macOS; Linux encodes inside its GStreamer pipelines instead. Every backend is
//! optional: callers keep an openh264 encoder for the machines and formats the hardware refuses,
//! and fall back mid-stream when one fails.

#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "windows")]
pub(crate) mod windows;

#[cfg(target_os = "macos")]
pub(crate) use macos as hardware;
#[cfg(target_os = "windows")]
pub(crate) use windows as hardware;

/// One hardware encoder's output format. Bounds come from the caller because a screen frame
/// and a camera frame have very different limits.
#[derive(Clone, Copy)]
pub(crate) struct Config {
	pub width: u32,
	pub height: u32,
	pub fps: u32,
	pub bit_rate: u32,
	/// Largest encoded access unit the caller's transport accepts.
	pub max_bytes: usize,
	/// Screen sharing already ships Main; the camera keeps the Baseline profile its
	/// software encoder has always sent, so its wire format is unchanged.
	pub profile: Profile,
}

/// H.264 profile requested from the hardware encoder.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
	Baseline,
	#[cfg_attr(target_os = "linux", allow(dead_code))]
	Main,
}

/// Packed layout of the pictures handed to a hardware encoder.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceFormat {
	/// Screen capture delivers 32-bit BGRA.
	Bgra,
	/// The camera delivers 24-bit RGB.
	Rgb,
}

#[cfg(target_os = "macos")]
impl SourceFormat {
	pub(crate) fn bytes_per_pixel(self) -> usize {
		match self {
			Self::Bgra => 4,
			Self::Rgb => 3,
		}
	}
}

/// Sets an integer GStreamer property when `element` declares it with a matching integer
/// `ParamSpec` (and, when `require_mutable_playing` is true, permits live updates while playing).
/// Returns `true` when the property was set, or `false` when missing, incompatible, out of range,
/// or immutable while playing.
#[cfg(target_os = "linux")]
pub(crate) fn set_gst_int_property(
	element: &gstreamer::Element,
	name: &str,
	value: i64,
	require_mutable_playing: bool,
) -> bool {
	use gstreamer::prelude::ObjectExt;
	let Some(spec) = element.find_property(name) else {
		return false;
	};
	if require_mutable_playing && !spec.flags().contains(gstreamer::PARAM_FLAG_MUTABLE_PLAYING) {
		return false;
	}
	match spec.value_type() {
		gstreamer::glib::Type::I32 => {
			let Ok(value) = i32::try_from(value) else {
				return false;
			};
			element.set_property(name, value);
		}
		gstreamer::glib::Type::U32 => {
			let Ok(value) = u32::try_from(value) else {
				return false;
			};
			element.set_property(name, value);
		}
		gstreamer::glib::Type::I64 => element.set_property(name, value),
		gstreamer::glib::Type::U64 => {
			let Ok(value) = u64::try_from(value) else {
				return false;
			};
			element.set_property(name, value);
		}
		_ => return false,
	}
	true
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
	use super::*;
	use gstreamer::prelude::ObjectExt;

	#[test]
	fn gst_int_property_validates_spec_type_range_and_play_mutability() {
		if gstreamer::init().is_err() {
			return;
		}
		let Ok(element) = gstreamer::ElementFactory::make("queue").build() else {
			return;
		};
		assert!(!set_gst_int_property(
			&element,
			"mashcord-no-such-property",
			1,
			false
		));
		// `silent` is a boolean property, not an integer.
		assert!(!set_gst_int_property(&element, "silent", 1, false));
		// `max-size-buffers` is a u32 property: negative or >u32::MAX must be rejected cleanly.
		assert!(!set_gst_int_property(
			&element,
			"max-size-buffers",
			-1,
			false
		));
		assert!(!set_gst_int_property(
			&element,
			"max-size-buffers",
			i64::from(u32::MAX) + 1,
			false
		));
		assert!(set_gst_int_property(&element, "max-size-buffers", 7, true));
		assert_eq!(element.property::<u32>("max-size-buffers"), 7);
	}
}
