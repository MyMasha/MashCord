//! A temporary, human-operated verification widget. Never receives the account token.
use client_core::captcha::{Challenge, Solution};
#[cfg(not(target_os = "linux"))]
use std::sync::Arc;

#[cfg(target_os = "windows")]
use std::borrow::Cow;
#[cfg(any(not(target_os = "linux"), test))]
use std::{
	sync::{
		Mutex, PoisonError,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant},
};
#[cfg(target_os = "windows")]
use wry::WebViewBuilderExtWindows;
#[cfg(not(target_os = "linux"))]
use wry::{WebView, WebViewBuilder};

/// The verification page's address. The page is local (a base URL on macOS and Linux, an
/// intercepted request on Windows): no Discord document is fetched and no token is present.
pub(crate) const PAGE: &str = "https://discord.com/channels/@me";

/// An HTTP CONNECT proxy shared with REST, so the webview takes the client's network route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proxy {
	pub host: String,
	pub port: u16,
}

#[cfg(target_os = "linux")]
#[path = "captcha_linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::CaptchaView;

#[cfg(any(not(target_os = "linux"), test))]
const CAPTCHA_LIFETIME: Duration = Duration::from_secs(300);

#[cfg(any(not(target_os = "linux"), test))]
struct CaptchaHandoff {
	opened: Instant,
	capability: zeroize::Zeroizing<String>,
	closed: AtomicBool,
	delivered: AtomicBool,
	result: Mutex<Option<Result<Solution, &'static str>>>,
}

#[cfg(any(not(target_os = "linux"), test))]
impl CaptchaHandoff {
	fn new(opened: Instant, capability: String) -> Self {
		Self {
			opened,
			capability: zeroize::Zeroizing::new(capability),
			closed: AtomicBool::new(false),
			delivered: AtomicBool::new(false),
			result: Mutex::new(None),
		}
	}

	fn active_at(&self, now: Instant) -> bool {
		!self.closed.load(Ordering::Acquire)
			&& now.saturating_duration_since(self.opened) <= CAPTCHA_LIFETIME
	}

	fn active(&self) -> bool {
		self.active_at(Instant::now())
	}

	fn accept_at(&self, now: Instant, uri: &str, body: &str) -> bool {
		if !self.active_at(now)
			|| self.delivered.load(Ordering::Acquire)
			|| !own_origin(uri)
			|| body.len() > 8270
		{
			return false;
		}
		let Some(result) = parse_result(body, self.capability.as_str()) else {
			return false;
		};
		let mut slot = self.result.lock().unwrap_or_else(PoisonError::into_inner);
		if !self.active_at(now) || self.delivered.swap(true, Ordering::AcqRel) {
			return false;
		}
		*slot = Some(result);
		true
	}

	fn accept(&self, uri: &str, body: &str) -> bool {
		self.accept_at(Instant::now(), uri, body)
	}

	fn take_at(&self, now: Instant) -> Option<Result<Solution, &'static str>> {
		let mut slot = self.result.lock().unwrap_or_else(PoisonError::into_inner);
		if !self.active_at(now) {
			self.closed.store(true, Ordering::Release);
			slot.take();
			return None;
		}
		slot.take()
	}

	fn take(&self) -> Option<Result<Solution, &'static str>> {
		self.take_at(Instant::now())
	}

	fn close(&self) {
		self.closed.store(true, Ordering::Release);
		self.result
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.take();
	}
}

#[cfg(not(target_os = "linux"))]
pub struct CaptchaView {
	view: WebView,
	handoff: Arc<CaptchaHandoff>,
}

#[cfg(not(target_os = "linux"))]
impl CaptchaView {
	pub fn open(
		parent: Arc<winit::window::Window>,
		challenge: &Challenge,
		dark: bool,
		proxy: Option<&Proxy>,
		wake: impl Fn() + Send + Sync + 'static,
	) -> Result<Self, &'static str> {
		Self::build(
			parent,
			challenge,
			dark,
			proxy,
			wake,
			include_str!("captcha.js"),
		)
	}
	fn build(
		parent: Arc<winit::window::Window>,
		challenge: &Challenge,
		dark: bool,
		proxy: Option<&Proxy>,
		wake: impl Fn() + Send + Sync + 'static,
		script: &str,
	) -> Result<Self, &'static str> {
		let (capability, _, html) = page(challenge, dark)?;
		let script = script.replace(
			"__MASHCORD_CAPTCHA_CONFIG__",
			&config(challenge, dark, &capability).to_string(),
		);
		let handoff = Arc::new(CaptchaHandoff::new(Instant::now(), capability));
		let ipc_handoff = handoff.clone();
		let builder = WebViewBuilder::new()
			.with_visible(false)
			.with_incognito(true)
			.with_devtools(false)
			.with_initialization_script_for_main_only(script, true)
			.with_navigation_handler(|url| own_origin(&url) || hcaptcha_origin(&url))
			.with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
			.with_download_started_handler(|_, _| false)
			.with_ipc_handler(move |request| {
				// Wry binds WebView2's top-level WebMessageReceived, not its frame events.
				// The main-only bootstrap also checks window.top and keeps the capability private.
				let uri = request.uri().to_string();
				if !own_origin(&uri) || request.body().len() > 8270 {
					return;
				}
				let body = zeroize::Zeroizing::new(request.into_body());
				if ipc_handoff.accept(&uri, &body) {
					wake();
				}
			});
		// WebView2 serves the `discord` protocol as https://discord.com/…, only inside this view.
		#[cfg(target_os = "windows")]
		let builder = builder
			.with_https_scheme(true)
			.with_custom_protocol("discord".into(), move |_, request| {
				let valid = request.method() == "GET" && request.uri() == "discord://com/channels/@me";
				wry::http::Response::builder().status(if valid {200} else {404})
					.header("Content-Type", "text/html; charset=utf-8")
					.header("Cache-Control", "no-store")
					.header("Content-Security-Policy", "default-src 'none'; script-src https://hcaptcha.com https://*.hcaptcha.com; frame-src https://hcaptcha.com https://*.hcaptcha.com; connect-src https://hcaptcha.com https://*.hcaptcha.com; style-src 'unsafe-inline' https://hcaptcha.com https://*.hcaptcha.com; img-src data: https://hcaptcha.com https://*.hcaptcha.com; base-uri 'none'; form-action 'none'")
					.body(Cow::Owned(if valid {html.as_bytes().to_vec()} else {Vec::new()}))
					.unwrap_or_else(|_| wry::http::Response::new(Cow::Borrowed(&[])))
			})
			.with_url("discord://com/channels/@me");
		// wry's macOS proxy needs a macOS 14 symbol, so macOS keeps the OS route.
		#[cfg(target_os = "macos")]
		let _ = proxy;
		#[cfg(target_os = "windows")]
		let builder = match proxy {
			Some(proxy) => {
				proxy_uri(proxy)?;
				builder.with_proxy_config(wry::ProxyConfig::Http(wry::ProxyEndpoint {
					host: proxy.host.clone(),
					port: proxy.port.to_string(),
				}))
			}
			None => builder,
		};
		let view = builder
			.build_as_child(parent.as_ref())
			.map_err(|_| "The native verification window could not open.")?;
		#[cfg(target_os = "macos")]
		load_page(&view, &html)?;
		Ok(Self { view, handoff })
	}
	pub fn set_bounds(&self, x: i32, y: i32, width: u32, height: u32) {
		if self
			.view
			.set_bounds(wry::Rect {
				position: wry::dpi::PhysicalPosition::new(x, y).into(),
				size: wry::dpi::PhysicalSize::new(width, height).into(),
			})
			.is_ok()
		{
			let _ = self.view.set_visible(width > 0 && height > 0);
		}
	}
	pub fn poll(&self) -> Option<Result<Solution, &'static str>> {
		self.handoff.take()
	}
	pub fn expired(&self) -> bool {
		!self.handoff.active()
	}
}

#[cfg(not(target_os = "linux"))]
impl Drop for CaptchaView {
	fn drop(&mut self) {
		self.handoff.close();
	}
}

/// WKWebView keeps a base URL for a string document; wry's own `with_html` passes none.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn load_page(view: &WebView, html: &str) -> Result<(), &'static str> {
	use objc2_foundation::{NSString, NSURL};
	use wry::WebViewExtMacOS;
	let base = NSURL::URLWithString(&NSString::from_str(PAGE))
		.ok_or("The native verification window could not open.")?;
	// SAFETY: runs on the main thread that built the view, with retained Foundation objects.
	unsafe {
		view.webview()
			.loadHTMLString_baseURL(&NSString::from_str(html), Some(&base));
	}
	Ok(())
}

fn config(challenge: &Challenge, dark: bool, capability: &str) -> serde_json::Value {
	serde_json::json!({"capability": capability, "sitekey": challenge.sitekey(), "rqdata": challenge.rqdata(), "invisible": challenge.invisible(), "dark": dark})
}

pub(super) fn page(
	challenge: &Challenge,
	dark: bool,
) -> Result<(String, String, String), &'static str> {
	let mut random = [0_u8; 32];
	getrandom::fill(&mut random).map_err(|_| "Verification could not start.")?;
	let capability = random
		.iter()
		.map(|byte| format!("{byte:02x}"))
		.collect::<String>()
		+ ":";
	let config = config(challenge, dark, &capability);
	let script =
		include_str!("captcha.js").replace("__MASHCORD_CAPTCHA_CONFIG__", &config.to_string());
	let html = include_str!("captcha.html")
		.replace("__THEME__", if dark { "dark" } else { "light" })
		.replace("__BACKGROUND__", if dark { "#18191c" } else { "#f7f8fa" })
		.replace("__FOREGROUND__", if dark { "#dbdee1" } else { "#313338" });
	Ok((capability, script, html))
}

pub(super) fn parse_result(body: &str, capability: &str) -> Option<Result<Solution, &'static str>> {
	if body.len() > 8270 {
		return None;
	}
	let payload = body.strip_prefix(capability)?;
	Some(if let Some(value) = payload.strip_prefix("verified:") {
		Ok(Solution::new(value.to_owned())?)
	} else {
		Err(match payload {
			"cancelled:" => "Verification cancelled.",
			"expired:" => "Verification expired. Please try again.",
			"error:" => "Verification could not load. Try again or open the invite in Discord.",
			_ => return None,
		})
	})
}

#[cfg(any(not(target_os = "linux"), test))]
fn own_origin(value: &str) -> bool {
	value == PAGE
}

pub(crate) fn hcaptcha_origin(value: &str) -> bool {
	url::Url::parse(value).is_ok_and(|url| {
		url.scheme() == "https"
			&& url.username().is_empty()
			&& url.password().is_none()
			&& url.port_or_known_default() == Some(443)
			&& url
				.host_str()
				.is_some_and(|host| host == "hcaptcha.com" || host.ends_with(".hcaptcha.com"))
	})
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn verification_storage_domains(
	expected: &str,
	current: Option<&str>,
	requesting: Option<&str>,
) -> bool {
	current == Some(expected)
		&& requesting
			.is_some_and(|domain| domain == "hcaptcha.com" || domain.ends_with(".hcaptcha.com"))
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(super) fn proxy_uri(proxy: &Proxy) -> Result<String, &'static str> {
	if proxy.host.is_empty()
		|| proxy.host.len() > 255
		|| proxy.port == 0
		|| proxy
			.host
			.chars()
			.any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '@' | '/' | '?' | '#'))
	{
		return Err("The proxy address is invalid.");
	}
	let uri = if proxy.host.contains(':') && !proxy.host.starts_with('[') {
		format!("http://[{}]:{}", proxy.host, proxy.port)
	} else {
		format!("http://{}:{}", proxy.host, proxy.port)
	};
	let parsed = url::Url::parse(&uri).map_err(|_| "The proxy address is invalid.")?;
	if parsed.scheme() != "http"
		|| parsed.host_str().is_none()
		|| parsed.port_or_known_default() != Some(proxy.port)
		|| !parsed.username().is_empty()
		|| parsed.password().is_some()
		|| parsed.path() != "/"
		|| parsed.query().is_some()
		|| parsed.fragment().is_some()
	{
		return Err("The proxy address is invalid.");
	}
	Ok(uri)
}

#[cfg(test)]
mod tests {
	#[test]
	fn verification_storage_requires_the_expected_page_and_hcaptcha() {
		for page in ["discord.com", "verification.invalid"] {
			for domain in ["hcaptcha.com", "newassets.hcaptcha.com"] {
				assert!(super::verification_storage_domains(
					page,
					Some(page),
					Some(domain)
				));
			}
			for domain in [
				None,
				Some("evil.test"),
				Some("hcaptcha.com.evil.test"),
				Some("evilhcaptcha.com"),
			] {
				assert!(!super::verification_storage_domains(
					page,
					Some(page),
					domain
				));
			}
			for current in [None, Some("evil.test"), Some("discord.com.evil.test")] {
				assert!(!super::verification_storage_domains(
					page,
					current,
					Some("hcaptcha.com")
				));
			}
		}
		assert!(!super::verification_storage_domains(
			"discord.com",
			Some("verification.invalid"),
			Some("hcaptcha.com")
		));
	}

	#[test]
	fn ipc_is_restricted_to_the_local_verification_page() {
		assert!(super::own_origin("https://discord.com/channels/@me"));
		for url in [
			"https://discord.com/",
			"https://discord.com.evil.test/channels/@me",
			"http://discord.com/channels/@me",
			"https://user@discord.com/channels/@me",
			"https://discord.com:444/channels/@me",
			"https://discord.com/channels/@me?next=1",
		] {
			assert!(!super::own_origin(url));
		}
	}

	#[test]
	fn proxy_uri_validates_host_and_port_and_brackets_ipv6() {
		assert_eq!(
			super::proxy_uri(&super::Proxy {
				host: "127.0.0.1".into(),
				port: 8080,
			}),
			Ok("http://127.0.0.1:8080".into())
		);
		assert_eq!(
			super::proxy_uri(&super::Proxy {
				host: "::1".into(),
				port: 8080,
			}),
			Ok("http://[::1]:8080".into())
		);
		for (host, port) in [
			("", 8080),
			("127.0.0.1", 0),
			("user@127.0.0.1", 8080),
			("127.0.0.1/path", 8080),
			("127.0.0.1\r\n", 8080),
			("127.0.0.1?q=1", 8080),
		] {
			assert!(
				super::proxy_uri(&super::Proxy {
					host: host.into(),
					port,
				})
				.is_err(),
				"{host}:{port}"
			);
		}
	}

	#[test]
	fn captcha_handoff_is_one_shot_and_enforces_expiry_and_close() {
		use super::{CAPTCHA_LIFETIME, CaptchaHandoff, Duration, Instant, PAGE};
		let capability = "a".repeat(64) + ":";
		let valid = capability.clone() + "verified:synthetic-passcode";
		let opened = Instant::now();
		let expired = opened + CAPTCHA_LIFETIME + Duration::from_secs(1);

		let handoff = CaptchaHandoff::new(opened, capability.clone());
		assert!(handoff.active());
		assert!(!handoff.accept("https://hcaptcha.com/", &valid));
		assert!(!handoff.accept(PAGE, "wrong:verified:synthetic-passcode"));
		assert!(handoff.accept(PAGE, &valid));
		assert!(!handoff.accept(PAGE, &valid));
		assert!(handoff.take().is_some_and(|result| result.is_ok()));
		assert!(handoff.take().is_none());
		// A second payload after draining must still be rejected.
		assert!(!handoff.accept(PAGE, &valid));
		assert!(handoff.take().is_none());

		// A buffered payload must be cleared and refused once the lifetime expires.
		let buffered = CaptchaHandoff::new(opened, capability.clone());
		assert!(buffered.accept_at(opened, PAGE, &valid));
		assert!(!buffered.active_at(expired));
		assert!(buffered.take_at(expired).is_none());
		assert!(buffered.take_at(opened).is_none());

		// An expired handoff must reject new payloads outright.
		let late = CaptchaHandoff::new(opened, capability.clone());
		assert!(!late.accept_at(expired, PAGE, &valid));
		assert!(late.take_at(opened).is_none());

		// Closing clears any buffered result and rejects subsequent payloads.
		let closing = CaptchaHandoff::new(opened, capability);
		assert!(closing.accept(PAGE, &valid));
		closing.close();
		assert!(!closing.active());
		assert!(closing.take().is_none());
	}
	#[cfg(target_os = "windows")]
	#[test]
	#[ignore = "opens an offline native WebView2 window; never contacts hCaptcha"]
	fn native_local_page_and_ipc() {
		use super::*;
		use winit::{
			application::ApplicationHandler,
			event::WindowEvent,
			event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
			platform::windows::EventLoopBuilderExtWindows,
			window::{Window, WindowId},
		};
		struct App {
			view: Option<CaptchaView>,
			window: Option<Arc<Window>>,
			deadline: Instant,
			success: bool,
		}
		impl ApplicationHandler for App {
			fn resumed(&mut self, event_loop: &ActiveEventLoop) {
				if self.window.is_some() {
					return;
				}
				let window = Arc::new(
					event_loop
						.create_window(
							Window::default_attributes()
								.with_title("MashCord — offline verification smoke")
								.with_inner_size(winit::dpi::PhysicalSize::new(500, 400)),
						)
						.expect("test window"),
				);
				let challenge = Challenge::new("synthetic-sitekey".into(), None, None, None, false)
					.expect("synthetic challenge");
				let script = r#"(() => { const config = __MASHCORD_CAPTCHA_CONFIG__; document.addEventListener('DOMContentLoaded', () => { if(window === window.top && location.href === 'https://discord.com/channels/@me' && document.getElementById('captcha')) { document.getElementById('status').textContent = 'Offline verification surface loaded.'; window.ipc.postMessage(config.capability + 'verified:synthetic-passcode'); } }); })();"#;
				let view =
					CaptchaView::build(window.clone(), &challenge, true, None, || {}, script)
						.expect("native webview");
				view.set_bounds(0, 0, 500, 400);
				self.view = Some(view);
				self.window = Some(window);
			}
			fn window_event(
				&mut self,
				event_loop: &ActiveEventLoop,
				_: WindowId,
				event: WindowEvent,
			) {
				if matches!(event, WindowEvent::CloseRequested) {
					event_loop.exit();
				}
			}
			fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
				if self
					.view
					.as_ref()
					.and_then(CaptchaView::poll)
					.is_some_and(|value| value.is_ok())
				{
					self.success = true;
					event_loop.exit();
				}
				if Instant::now() >= self.deadline {
					event_loop.exit();
				}
				event_loop.set_control_flow(ControlFlow::WaitUntil(
					Instant::now() + Duration::from_millis(20),
				));
			}
		}
		let event_loop = EventLoop::builder()
			.with_any_thread(true)
			.build()
			.expect("event loop");
		let mut app = App {
			view: None,
			window: None,
			deadline: Instant::now() + Duration::from_secs(20),
			success: false,
		};
		event_loop.run_app(&mut app).expect("native event loop");
		assert!(
			app.success,
			"local custom-protocol page must load and return its capability-bound result"
		);
	}
}
