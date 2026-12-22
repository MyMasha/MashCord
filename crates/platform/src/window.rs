//! Native window helpers: macOS title-bar appearance and Windows foreground occlusion.

/// Toggles the native macOS title bar without recreating the window or its webviews.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn set_native_title_bar(
	window: &winit::window::Window,
	native: bool,
) -> Result<(), &'static str> {
	use objc2::MainThreadMarker;
	use objc2_app_kit::{NSView, NSWindowStyleMask, NSWindowTitleVisibility};
	use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

	let _main = MainThreadMarker::new().ok_or("Window appearance requires the main thread.")?;
	let RawWindowHandle::AppKit(handle) = window
		.window_handle()
		.map_err(|_| "Native window unavailable.")?
		.as_raw()
	else {
		return Err("Expected a macOS window.");
	};
	// SAFETY: winit owns this NSView for the borrowed window's lifetime; AppKit access
	// stays on the main thread and the containing window is retained while in use.
	let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
	let window = view.window().ok_or("Native window unavailable.")?;
	let mut style = window.styleMask();
	if style.contains(NSWindowStyleMask::FullSizeContentView) == native {
		style.set(NSWindowStyleMask::FullSizeContentView, !native);
		window.setStyleMask(style);
		window.setTitlebarAppearsTransparent(!native);
		window.setTitleVisibility(if native {
			NSWindowTitleVisibility::Visible
		} else {
			NSWindowTitleVisibility::Hidden
		});
	}
	Ok(())
}

/// Reports whether `hwnd_raw` is completely covered by a visible, opaque foreground window
/// (such as a fullscreen/borderless game or maximized app) on Windows.
///
/// Always returns `false` on non-Windows platforms or when `hwnd_raw` is null/invalid.
#[must_use]
pub fn is_window_occluded_by_fullscreen_app(hwnd_raw: isize) -> bool {
	#[cfg(target_os = "windows")]
	{
		windows_occlusion::is_occluded(hwnd_raw)
	}
	#[cfg(not(target_os = "windows"))]
	{
		let _ = hwnd_raw;
		false
	}
}

#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bounds {
	left: i32,
	top: i32,
	right: i32,
	bottom: i32,
}

#[cfg(any(target_os = "windows", test))]
impl Bounds {
	const fn is_non_empty(self) -> bool {
		self.right > self.left && self.bottom > self.top
	}

	/// Whether `self` completely covers `inner` (both must have positive area).
	const fn contains(self, inner: Self) -> bool {
		self.is_non_empty()
			&& inner.is_non_empty()
			&& self.left <= inner.left
			&& self.top <= inner.top
			&& self.right >= inner.right
			&& self.bottom >= inner.bottom
	}

	const fn intersect(self, other: Self) -> Self {
		Self {
			left: if self.left > other.left {
				self.left
			} else {
				other.left
			},
			top: if self.top > other.top {
				self.top
			} else {
				other.top
			},
			right: if self.right < other.right {
				self.right
			} else {
				other.right
			},
			bottom: if self.bottom < other.bottom {
				self.bottom
			} else {
				other.bottom
			},
		}
	}
}

/// Whether `GetLayeredWindowAttributes` flags/alpha represent a fully opaque `WS_EX_LAYERED`
/// window (no color-key cutouts and no alpha below 255).
#[cfg(any(target_os = "windows", test))]
const fn is_opaque_layered_attributes(flags: u32, alpha: u8) -> bool {
	const LWA_COLORKEY_BIT: u32 = 0x1;
	const LWA_ALPHA_BIT: u32 = 0x2;
	(flags & LWA_COLORKEY_BIT) == 0 && ((flags & LWA_ALPHA_BIT) == 0 || alpha == u8::MAX)
}

#[cfg(target_os = "windows")]
mod windows_occlusion {
	use super::{Bounds, is_opaque_layered_attributes};
	use windows::Win32::{
		Foundation::{HWND, RECT},
		Graphics::{
			Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
			Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
		},
		UI::WindowsAndMessaging::{
			GW_HWNDNEXT, GWL_EXSTYLE, GetDesktopWindow, GetForegroundWindow,
			GetLayeredWindowAttributes, GetShellWindow, GetWindow, GetWindowLongPtrW,
			GetWindowRect, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
			LAYERED_WINDOW_ATTRIBUTES_FLAGS, WS_EX_LAYERED, WS_EX_TRANSPARENT,
		},
	};

	/// Upper bound on Z-order walks to guard against concurrent window-list mutations.
	const MAX_Z_ORDER_STEPS: usize = 4096;

	impl Bounds {
		const fn from_rect(rect: RECT) -> Self {
			Self {
				left: rect.left,
				top: rect.top,
				right: rect.right,
				bottom: rect.bottom,
			}
		}
	}

	#[allow(unsafe_code)]
	pub(super) fn is_occluded(hwnd_raw: isize) -> bool {
		if hwnd_raw == 0 {
			return false;
		}
		let target = HWND(hwnd_raw as *mut core::ffi::c_void);
		// SAFETY: `GetForegroundWindow` takes no arguments and returns a top-level HWND or null.
		let foreground = unsafe { GetForegroundWindow() };
		is_occluded_by(target, foreground)
	}

	#[allow(unsafe_code)]
	pub(super) fn is_occluded_by(target: HWND, foreground: HWND) -> bool {
		if target.0.is_null() || foreground.0.is_null() || foreground == target {
			return false;
		}
		// SAFETY: Win32 window-state queries validate HWNDs internally without dereferencing memory.
		let target_visible = unsafe {
			IsWindow(Some(target)).as_bool()
				&& IsWindowVisible(target).as_bool()
				&& !IsIconic(target).as_bool()
		};
		if !target_visible {
			return false;
		}
		// SAFETY: Read-only global desktop/shell handle queries.
		let (desktop, shell) = unsafe { (GetDesktopWindow(), GetShellWindow()) };
		if foreground == desktop || foreground == shell {
			return false;
		}
		// SAFETY: Win32 window-state queries validate HWNDs internally.
		let fg_visible = unsafe {
			IsWindow(Some(foreground)).as_bool()
				&& IsWindowVisible(foreground).as_bool()
				&& !IsIconic(foreground).as_bool()
		};
		if !fg_visible || is_cloaked(foreground) || !is_opaque_window(foreground) {
			return false;
		}
		if !is_above_in_z_order(foreground, target) {
			return false;
		}
		let Some(fg_bounds) = visible_window_bounds(foreground) else {
			return false;
		};
		let Some(mut target_bounds) = visible_window_bounds(target) else {
			return false;
		};
		// Maximized windows on Windows extend invisible resize borders outside their monitor's
		// work area (typically 8 px); clip to the monitor work area so a borderless fullscreen
		// or maximized foreground app covering that monitor registers as full occlusion.
		// SAFETY: `IsZoomed` validates `target` internally.
		if unsafe { IsZoomed(target) }.as_bool()
			&& let Some(work_area) = monitor_work_area(target)
		{
			let clipped = target_bounds.intersect(work_area);
			if clipped.is_non_empty() {
				target_bounds = clipped;
			}
		}
		fg_bounds.contains(target_bounds)
	}

	#[allow(unsafe_code)]
	fn is_cloaked(hwnd: HWND) -> bool {
		let mut cloaked = 0u32;
		// SAFETY: `cloaked` is a valid writable `u32` matching `cbAttribute = size_of::<u32>()`.
		let result = unsafe {
			DwmGetWindowAttribute(
				hwnd,
				DWMWA_CLOAKED,
				(&mut cloaked as *mut u32).cast(),
				size_of::<u32>() as u32,
			)
		};
		result.is_ok() && cloaked != 0
	}

	#[allow(unsafe_code)]
	fn is_opaque_window(hwnd: HWND) -> bool {
		// SAFETY: `GetWindowLongPtrW` validates `hwnd` internally and returns extended style bits.
		let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
		if ex_style & WS_EX_TRANSPARENT.0 != 0 {
			return false;
		}
		if ex_style & WS_EX_LAYERED.0 != 0 {
			let mut alpha = 0u8;
			let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
			// SAFETY: `alpha` and `flags` are valid stack out-parameters.
			let result = unsafe {
				GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags))
			};
			// Per-pixel alpha windows (`UpdateLayeredWindow`) fail `GetLayeredWindowAttributes`;
			// conservatively treat them as potentially transparent.
			if result.is_err() || !is_opaque_layered_attributes(flags.0, alpha) {
				return false;
			}
		}
		true
	}

	/// Verifies `upper` sits in front of `lower` in top-level Z-order, preventing desktop/shell
	/// windows (e.g. `WorkerW`) or non-topmost apps behind an always-on-top MashCord from
	/// falsely reporting occlusion.
	#[allow(unsafe_code)]
	fn is_above_in_z_order(upper: HWND, lower: HWND) -> bool {
		let mut current = upper;
		for _ in 0..MAX_Z_ORDER_STEPS {
			// SAFETY: `GetWindow` traverses the kernel window list safely even on stale handles.
			let Ok(next) = (unsafe { GetWindow(current, GW_HWNDNEXT) }) else {
				return false;
			};
			if next == lower {
				return true;
			}
			if next == upper || next == current {
				return false;
			}
			current = next;
		}
		false
	}

	/// Returns the visible frame bounds via `DWMWA_EXTENDED_FRAME_BOUNDS` (excluding invisible
	/// resize shadow borders), falling back to `GetWindowRect` if DWM has no bounds yet.
	#[allow(unsafe_code)]
	fn visible_window_bounds(hwnd: HWND) -> Option<Bounds> {
		let mut rect = RECT::default();
		// SAFETY: `rect` is a valid writable `RECT` matching `cbAttribute = size_of::<RECT>()`.
		let dwm_ok = unsafe {
			DwmGetWindowAttribute(
				hwnd,
				DWMWA_EXTENDED_FRAME_BOUNDS,
				(&mut rect as *mut RECT).cast(),
				size_of::<RECT>() as u32,
			)
		}
		.is_ok();
		if dwm_ok {
			let bounds = Bounds::from_rect(rect);
			if bounds.is_non_empty() {
				return Some(bounds);
			}
		}
		// SAFETY: `rect` is a valid writable `RECT`.
		unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
		let bounds = Bounds::from_rect(rect);
		bounds.is_non_empty().then_some(bounds)
	}

	#[allow(unsafe_code)]
	fn monitor_work_area(hwnd: HWND) -> Option<Bounds> {
		// SAFETY: `MonitorFromWindow` validates `hwnd` and returns a display handle or null.
		let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
		if monitor.is_invalid() {
			return None;
		}
		let mut info = MONITORINFO {
			cbSize: size_of::<MONITORINFO>() as u32,
			..Default::default()
		};
		// SAFETY: `info` is stack-allocated with `cbSize` initialized.
		if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
			return None;
		}
		let bounds = Bounds::from_rect(info.rcWork);
		bounds.is_non_empty().then_some(bounds)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn bounds_containment_handles_covering_partial_and_empty_rects() {
		let full = Bounds {
			left: 0,
			top: 0,
			right: 1920,
			bottom: 1080,
		};
		let inside = Bounds {
			left: 100,
			top: 80,
			right: 1300,
			bottom: 900,
		};
		let partial = Bounds {
			left: 1000,
			top: 0,
			right: 2200,
			bottom: 1080,
		};
		let second_monitor = Bounds {
			left: 1920,
			top: 0,
			right: 3840,
			bottom: 1080,
		};
		let empty = Bounds {
			left: 10,
			top: 10,
			right: 10,
			bottom: 100,
		};

		assert!(full.contains(inside));
		assert!(full.contains(full));
		assert!(!full.contains(partial));
		assert!(!full.contains(second_monitor));
		assert!(!full.contains(empty));
		assert!(!empty.contains(inside));

		let maximized_overhang = Bounds {
			left: -8,
			top: -8,
			right: 1928,
			bottom: 1048,
		};
		let work_area = Bounds {
			left: 0,
			top: 0,
			right: 1920,
			bottom: 1040,
		};
		let clipped = maximized_overhang.intersect(work_area);
		assert_eq!(clipped, work_area);
		assert!(full.contains(clipped));
	}

	#[test]
	fn layered_attribute_opacity_rejects_translucent_and_colorkey_windows() {
		const LWA_COLORKEY: u32 = 0x1;
		const LWA_ALPHA: u32 = 0x2;
		assert!(is_opaque_layered_attributes(0, 0));
		assert!(is_opaque_layered_attributes(LWA_ALPHA, 255));
		assert!(!is_opaque_layered_attributes(LWA_ALPHA, 254));
		assert!(!is_opaque_layered_attributes(LWA_ALPHA, 0));
		assert!(!is_opaque_layered_attributes(LWA_COLORKEY, 255));
		assert!(!is_opaque_layered_attributes(LWA_ALPHA | LWA_COLORKEY, 255));
	}

	#[test]
	fn null_hwnd_is_never_occluded() {
		assert!(!is_window_occluded_by_fullscreen_app(0));
	}

	#[cfg(target_os = "windows")]
	#[allow(unsafe_code)]
	mod windows_tests {
		use super::super::windows_occlusion::is_occluded_by;
		use windows::{
			Win32::{
				Foundation::{COLORREF, HWND},
				UI::WindowsAndMessaging::{
					CreateWindowExW, DestroyWindow, HWND_TOP, LWA_ALPHA, LWA_COLORKEY,
					SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetLayeredWindowAttributes,
					SetWindowPos, WINDOW_EX_STYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE,
					WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
				},
			},
			core::w,
		};

		struct TestWindow(HWND);

		impl TestWindow {
			fn new(
				x: i32,
				y: i32,
				width: i32,
				height: i32,
				visible: bool,
				extra_ex_style: WINDOW_EX_STYLE,
			) -> Self {
				let style = if visible {
					WS_POPUP | WS_VISIBLE
				} else {
					WS_POPUP
				};
				// Off-screen tool window with `WS_EX_NOACTIVATE` so tests never flash or steal focus.
				// SAFETY: `STATIC` is a built-in window class; the returned HWND is destroyed on drop.
				let hwnd = unsafe {
					CreateWindowExW(
						WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | extra_ex_style,
						w!("STATIC"),
						w!("mashcord occlusion test"),
						style,
						x,
						y,
						width,
						height,
						None,
						None,
						None,
						None,
					)
				}
				.expect("create off-screen test window");
				Self(hwnd)
			}

			fn place_above(&self, other: &Self) {
				// Place `other` behind `self` without activating either window.
				// SAFETY: both HWNDs are live windows owned by this test thread.
				unsafe {
					let _ = SetWindowPos(
						self.0,
						Some(HWND_TOP),
						0,
						0,
						0,
						0,
						SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
					);
					let _ = SetWindowPos(
						other.0,
						Some(self.0),
						0,
						0,
						0,
						0,
						SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
					);
				}
			}
		}

		impl Drop for TestWindow {
			fn drop(&mut self) {
				// SAFETY: destroys only the test window created in `TestWindow::new`.
				let _ = unsafe { DestroyWindow(self.0) };
			}
		}

		#[test]
		fn opaque_covering_window_above_target_reports_occluded() {
			let target = TestWindow::new(-20_000, -20_000, 400, 300, true, WINDOW_EX_STYLE(0));
			let cover = TestWindow::new(-20_100, -20_100, 800, 600, true, WINDOW_EX_STYLE(0));
			cover.place_above(&target);

			assert!(is_occluded_by(target.0, cover.0));
			assert!(!is_occluded_by(target.0, target.0));
			// Placing target above cover must not report occluded (e.g. always-on-top or desktop).
			target.place_above(&cover);
			assert!(!is_occluded_by(target.0, cover.0));
		}

		#[test]
		fn partial_hidden_transparent_and_translucent_windows_do_not_occlude() {
			let target = TestWindow::new(-20_000, -20_000, 400, 300, true, WINDOW_EX_STYLE(0));

			let partial = TestWindow::new(-20_000, -20_000, 200, 300, true, WINDOW_EX_STYLE(0));
			partial.place_above(&target);
			assert!(!is_occluded_by(target.0, partial.0));

			let hidden = TestWindow::new(-20_100, -20_100, 800, 600, false, WINDOW_EX_STYLE(0));
			hidden.place_above(&target);
			assert!(!is_occluded_by(target.0, hidden.0));

			let click_through =
				TestWindow::new(-20_100, -20_100, 800, 600, true, WS_EX_TRANSPARENT);
			click_through.place_above(&target);
			assert!(!is_occluded_by(target.0, click_through.0));

			// Layered window without SetLayeredWindowAttributes (per-pixel alpha): conservative false.
			let per_pixel_layered =
				TestWindow::new(-20_100, -20_100, 800, 600, true, WS_EX_LAYERED);
			per_pixel_layered.place_above(&target);
			assert!(!is_occluded_by(target.0, per_pixel_layered.0));

			// Semi-transparent layered window (alpha < 255): false.
			// SAFETY: `per_pixel_layered` is a live `WS_EX_LAYERED` window owned by this test.
			unsafe {
				SetLayeredWindowAttributes(per_pixel_layered.0, COLORREF(0), 200, LWA_ALPHA)
					.unwrap();
			}
			assert!(!is_occluded_by(target.0, per_pixel_layered.0));

			// Color-keyed layered window: false.
			// SAFETY: `per_pixel_layered` is a live `WS_EX_LAYERED` window owned by this test.
			unsafe {
				SetLayeredWindowAttributes(
					per_pixel_layered.0,
					COLORREF(0),
					255,
					LWA_ALPHA | LWA_COLORKEY,
				)
				.unwrap();
			}
			assert!(!is_occluded_by(target.0, per_pixel_layered.0));

			// Fully opaque layered window (alpha == 255, no colorkey): true.
			// SAFETY: `per_pixel_layered` is a live `WS_EX_LAYERED` window owned by this test.
			unsafe {
				SetLayeredWindowAttributes(per_pixel_layered.0, COLORREF(0), 255, LWA_ALPHA)
					.unwrap();
			}
			assert!(is_occluded_by(target.0, per_pixel_layered.0));
		}
	}
}
