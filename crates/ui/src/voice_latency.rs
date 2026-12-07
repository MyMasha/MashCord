use crate::{design, i18n, icons};
use egui::{Align2, FontId, Pos2, Response, RichText, Sense, Shape, Stroke, Ui, vec2};
use std::time::Duration;

const SAMPLES: usize = 24;
const MAX_ENDPOINT_BYTES: usize = 128;

/// Default MashCord voice transport cipher (negotiated by `discord-voice`).
pub const DEFAULT_TRANSPORT_CIPHER: &str = "aead_xchacha20_poly1305_rtpsize";
/// Default MashCord voice audio codec.
pub const DEFAULT_AUDIO_CODEC: &str = "Opus 48 kHz";

/// Non-secret RTC connection metadata displayed in the voice connection info popout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtcConnectionInfo<'a> {
	/// Active voice server endpoint (sanitized to hostname/region before display or copy).
	pub endpoint: Option<&'a str>,
	/// Active audio codec label (e.g. `"Opus 48 kHz"`).
	pub audio_codec: &'a str,
	/// Active video codec label when camera or screen share video is active (e.g. `"H264"`).
	pub video_codec: Option<&'a str>,
	/// Active UDP transport encryption cipher mode.
	pub transport_cipher: &'a str,
	/// Negotiated DAVE E2EE voice privacy verification code / fingerprint, if ready.
	pub dave_privacy_code: Option<&'a str>,
	/// Optional packet loss percentage in tenths of a percent (`15` = `1.5%`).
	pub packet_loss_tenths: Option<u16>,
}

impl Default for RtcConnectionInfo<'_> {
	fn default() -> Self {
		Self {
			endpoint: None,
			audio_codec: DEFAULT_AUDIO_CODEC,
			video_codec: None,
			transport_cipher: DEFAULT_TRANSPORT_CIPHER,
			dave_privacy_code: None,
			packet_loss_tenths: None,
		}
	}
}

/// Sanitized RTC endpoint host and optional human-readable region derived from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SanitizedEndpoint {
	pub host: String,
	pub region: Option<String>,
}

/// Strips schemes, credentials, ports, paths, and query parameters from a voice endpoint,
/// returning a bounded lowercase ASCII hostname and an inferred region if recognized.
pub fn sanitize_rtc_endpoint(raw: &str) -> Option<SanitizedEndpoint> {
	let trimmed = raw.trim();
	if trimmed.is_empty() {
		return None;
	}
	let without_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
	let authority = without_scheme.split(['/', '?', '#']).next().unwrap_or("");
	// Never retain userinfo (e.g. `user:pass@host`).
	let host_port = authority
		.rsplit_once('@')
		.map_or(authority, |(_, host)| host);
	let host = host_port
		.split(':')
		.next()
		.unwrap_or("")
		.to_ascii_lowercase();
	if host.is_empty()
		|| host.len() > MAX_ENDPOINT_BYTES
		|| host.starts_with('.')
		|| host.ends_with('.')
		|| host.contains("..")
		|| !host
			.bytes()
			.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
	{
		return None;
	}
	let region = infer_rtc_region(&host);
	Some(SanitizedEndpoint { host, region })
}

fn infer_rtc_region(host: &str) -> Option<String> {
	let first_label = host.split('.').next()?;
	let stripped = first_label.trim_end_matches(|c: char| c.is_ascii_digit());
	if stripped.is_empty() {
		return None;
	}
	if let Some((_, label)) = model::voice_channel::RTC_REGIONS
		.iter()
		.find(|(slug, _)| *slug == stripped)
	{
		return Some((*label).to_owned());
	}
	// Accept numbered regional edge hosts (e.g. `seattle412.discord.media` -> `seattle`).
	if stripped.len() < first_label.len()
		&& (3..=24).contains(&stripped.len())
		&& stripped
			.bytes()
			.all(|b| b.is_ascii_lowercase() || b == b'-')
	{
		return Some(stripped.to_owned());
	}
	None
}

/// Recent voice signaling RTT samples for the current socket, oldest first.
#[derive(Clone, Copy, Default)]
pub struct VoiceLatency {
	millis: [u16; SAMPLES],
	len: usize,
}

impl VoiceLatency {
	pub fn push(&mut self, sample: Duration) {
		if self.len == SAMPLES {
			self.millis.copy_within(1.., 0);
		} else {
			self.len += 1;
		}
		self.millis[self.len - 1] = sample.as_millis().min(u128::from(u16::MAX)) as u16;
	}

	pub fn samples(&self) -> &[u16] {
		&self.millis[..self.len]
	}

	pub fn last_ms(&self) -> Option<u16> {
		self.samples().last().copied()
	}

	pub fn average_ms(&self) -> Option<u32> {
		let samples = self.samples();
		if samples.is_empty() {
			return None;
		}
		let sum: u32 = samples.iter().copied().map(u32::from).sum();
		let count = samples.len() as u32;
		Some((sum + count / 2) / count)
	}

	/// Mean absolute consecutive RTT jitter in milliseconds across the retained sample window.
	pub fn jitter_ms(&self) -> Option<f32> {
		let samples = self.samples();
		match samples.len() {
			0 => None,
			1 => Some(0.0),
			n => {
				let diffs: u32 = samples
					.windows(2)
					.map(|pair| u32::from(pair[0].abs_diff(pair[1])))
					.sum();
				Some(diffs as f32 / (n - 1) as f32)
			}
		}
	}

	/// Formats a redacted, credential-free connection debug summary suitable for clipboard export.
	///
	/// Never includes tokens, session IDs, userinfo, query strings, or raw verification codes.
	pub fn debug_summary(&self, info: &RtcConnectionInfo<'_>) -> String {
		let ping = match (self.last_ms(), self.average_ms()) {
			(Some(last), Some(avg)) => format!("{last} ms (avg {avg} ms)"),
			_ => "pending".to_owned(),
		};
		let jitter = self
			.jitter_ms()
			.map_or_else(|| "pending".to_owned(), |j| format!("{j:.1} ms"));
		let packet_loss = info.packet_loss_tenths.map_or_else(
			|| "n/a".to_owned(),
			|tenths| format!("{:.1}%", f32::from(tenths.min(1000)) / 10.0),
		);
		let endpoint = info.endpoint.and_then(sanitize_rtc_endpoint).map_or_else(
			|| "unavailable".to_owned(),
			|ep| match ep.region {
				Some(region) => format!("{} ({region})", ep.host),
				None => ep.host,
			},
		);
		let codec = match info.video_codec {
			Some(video) if !video.is_empty() => format!("{} / {video}", info.audio_codec),
			_ => info.audio_codec.to_owned(),
		};
		let encryption = if info.transport_cipher.is_empty() {
			DEFAULT_TRANSPORT_CIPHER
		} else {
			info.transport_cipher
		};
		let dave_enabled = info.dave_privacy_code.is_some();
		format!(
			"ping={ping}\njitter={jitter}\npacket_loss={packet_loss}\nendpoint={endpoint}\ncodec={codec}\nencryption={encryption}\ndave_enabled={dave_enabled}"
		)
	}

	pub(crate) fn popup(&self, trigger: Response, info: &RtcConnectionInfo<'_>) {
		let samples = self.samples();
		let trigger = match self.last_ms() {
			Some(last) => trigger.on_hover_ui(move |ui| {
				ui.label(milliseconds(u32::from(last)));
			}),
			None => trigger.on_hover_text("—"),
		};
		let popup_id = trigger.id.with("rtc-info-state");
		let code_open_id = popup_id.with("dave-code-open");
		let copied_id = popup_id.with("debug-copied-at");
		let fp_copied_id = popup_id.with("fingerprint-copied-at");
		show_popup(&trigger, |ui| {
			let colors = design::palette(ui);
			ui.spacing_mut().item_spacing.y = 6.0;

			if let (Some(last), Some(avg)) = (self.last_ms(), self.average_ms()) {
				let last_text = milliseconds(u32::from(last));
				let avg_text = milliseconds(avg);
				graph(ui, samples);
				ui.horizontal(|ui| {
					ui.label(
						RichText::new(i18n::translate_args(
							"voice-connection-average-ping",
							&[("value", &avg_text)],
						))
						.size(12.0),
					);
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.label(
							RichText::new(i18n::translate_args(
								"voice-connection-last-ping",
								&[("value", &last_text)],
							))
							.size(12.0)
							.color(colors.muted),
						);
					});
				});
			} else {
				ui.label(
					RichText::new(i18n::translate("voice-connection-ping-pending"))
						.size(12.0)
						.color(colors.muted),
				);
			}

			// Packet Loss & Jitter summary
			let jitter_label = self
				.jitter_ms()
				.map_or_else(|| "—".to_owned(), |j| format!("{j:.1} ms"));
			let loss_label = info.packet_loss_tenths.map_or_else(
				|| "N/A".to_owned(),
				|tenths| format!("{:.1}%", f32::from(tenths.min(1000)) / 10.0),
			);
			info_row(
				ui,
				"Jitter / Packet Loss",
				&format!("{jitter_label} · {loss_label}"),
				colors.text_strong,
			);

			ui.separator();

			// RTC Endpoint / Region (sanitized)
			let endpoint_display = info.endpoint.and_then(sanitize_rtc_endpoint).map_or_else(
				|| "Unavailable".to_owned(),
				|ep| match ep.region {
					Some(region) => format!("{region} · {}", ep.host),
					None => ep.host,
				},
			);
			info_row(ui, "RTC Endpoint", &endpoint_display, colors.text_strong);

			// Audio / Video Codec
			let codec_display = match info.video_codec {
				Some(video) if !video.is_empty() => format!("{} · {video}", info.audio_codec),
				_ => info.audio_codec.to_owned(),
			};
			info_row(ui, "Codecs", &codec_display, colors.text_strong);

			// Transport Encryption
			let cipher = if info.transport_cipher.is_empty() {
				DEFAULT_TRANSPORT_CIPHER
			} else {
				info.transport_cipher
			};
			info_row(ui, "Transport Cipher", cipher, colors.muted);

			ui.separator();

			// DAVE E2EE status + 1-click verification code viewer
			let mut show_code = ui
				.ctx()
				.data_mut(|d| *d.get_temp_mut_or_default::<bool>(code_open_id));
			ui.horizontal(|ui| {
				if info.dave_privacy_code.is_some() {
					let (icon_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
					icons::paint(
						ui.painter(),
						icons::Icon::Verified,
						icon_rect,
						colors.positive,
					);
					ui.label(
						RichText::new("DAVE E2EE Verified")
							.size(12.0)
							.strong()
							.color(colors.positive),
					);
				} else {
					let (icon_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
					icons::paint(ui.painter(), icons::Icon::Lock, icon_rect, colors.muted);
					ui.label(
						RichText::new("DAVE E2EE Pending")
							.size(12.0)
							.color(colors.muted),
					);
				}
			});
			if let Some(code) = info.dave_privacy_code {
				let toggle_label = if show_code {
					"Hide DAVE Verification Code"
				} else {
					"View DAVE Verification Code"
				};
				let toggle = ui.add_sized(
					vec2(ui.available_width(), 26.0),
					egui::Button::new(RichText::new(toggle_label).size(12.0))
						.fill(colors.raised)
						.stroke(Stroke::new(1.0, colors.border))
						.corner_radius(6),
				);
				if toggle.clicked() {
					show_code = !show_code;
					ui.ctx()
						.data_mut(|d| d.insert_temp(code_open_id, show_code));
				}
				if show_code {
					egui::Frame::new()
						.fill(colors.base)
						.stroke(Stroke::new(1.0, colors.border))
						.corner_radius(6)
						.inner_margin(egui::Margin::same(8))
						.show(ui, |ui| {
							ui.set_width(ui.available_width());
							ui.add(
								egui::Label::new(
									RichText::new(code)
										.monospace()
										.size(11.5)
										.color(colors.text_strong),
								)
								.selectable(true)
								.wrap(),
							);
							ui.add_space(4.0);
							let now = ui.input(|i| i.time);
							let fp_copied_at = ui.ctx().data(|d| d.get_temp::<f64>(fp_copied_id));
							let fp_copied =
								fp_copied_at.is_some_and(|t| (0.0..2.0).contains(&(now - t)));
							if let Some(t) = fp_copied_at {
								let remaining = 2.0 - (now - t);
								if remaining > 0.0 {
									ui.ctx().request_repaint_after(Duration::from_secs_f64(
										remaining.min(2.0),
									));
								}
							}
							if ui
								.add_sized(
									vec2(ui.available_width(), 24.0),
									egui::Button::new(
										RichText::new(if fp_copied {
											"Copied Fingerprint"
										} else {
											"Copy Fingerprint"
										})
										.size(11.5)
										.color(if fp_copied {
											colors.positive
										} else {
											colors.text_strong
										}),
									),
								)
								.clicked()
							{
								ui.ctx().copy_text(code.to_owned());
								ui.ctx().data_mut(|d| d.insert_temp(fp_copied_id, now));
							}
						});
				}
			}

			ui.separator();

			// Copy redacted debug info button
			let now = ui.input(|i| i.time);
			let copied_at = ui.ctx().data(|d| d.get_temp::<f64>(copied_id));
			let copied = copied_at.is_some_and(|t| (0.0..2.0).contains(&(now - t)));
			if let Some(t) = copied_at {
				let remaining = 2.0 - (now - t);
				if remaining > 0.0 {
					ui.ctx()
						.request_repaint_after(Duration::from_secs_f64(remaining.min(2.0)));
				}
			}
			let copy_label = if copied {
				"Copied Debug Info"
			} else {
				"Copy Debug Info"
			};
			let copy_btn = ui.add_sized(
				vec2(ui.available_width(), 28.0),
				egui::Button::new(RichText::new(copy_label).size(12.0).color(if copied {
					colors.positive
				} else {
					colors.text_strong
				}))
				.fill(colors.raised)
				.stroke(Stroke::new(1.0, colors.border))
				.corner_radius(6),
			);
			if copy_btn
				.on_hover_text("Copy redacted, credential-free RTC diagnostics to clipboard")
				.clicked()
			{
				ui.ctx().copy_text(self.debug_summary(info));
				ui.ctx().data_mut(|d| d.insert_temp(copied_id, now));
			}

			ui.label(
				RichText::new(i18n::translate("voice-connection-ping-description"))
					.size(11.0)
					.color(colors.muted),
			);
		});
	}
}

fn info_row(ui: &mut Ui, label: &str, value: &str, value_color: egui::Color32) {
	let colors = design::palette(ui);
	ui.vertical(|ui| {
		ui.spacing_mut().item_spacing.y = 1.0;
		ui.label(RichText::new(label).size(11.0).color(colors.muted));
		ui.add(
			egui::Label::new(RichText::new(value).size(12.0).color(value_color))
				.truncate()
				.selectable(false),
		);
	});
}

fn milliseconds(millis: u32) -> String {
	i18n::translate_args(
		"voice-connection-ping-value",
		&[("millis", &millis.to_string())],
	)
}

fn show_popup(trigger: &Response, contents: impl FnOnce(&mut Ui)) {
	egui::Popup::menu(trigger)
		.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
		.width(300.0)
		.show(|ui| {
			ui.set_width(300.0);
			ui.horizontal(|ui| {
				ui.heading(i18n::translate("voice-connection-title"));
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					if icons::button(
						ui,
						icons::Icon::Close,
						24.0,
						&i18n::translate("dialog-header-close-dialog-esc"),
					)
					.clicked()
					{
						ui.close();
					}
				});
			});
			ui.separator();
			contents(ui);
		});
}

fn graph(ui: &mut Ui, samples: &[u16]) {
	if samples.is_empty() {
		return;
	}
	let colors = design::palette(ui);
	let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 88.0), Sense::hover());
	let painter = ui.painter_at(rect);
	painter.rect_filled(rect, 4, colors.base);
	let plot = rect.shrink(8.0);
	let right = (plot.right() - 36.0).max(plot.left() + 1.0);
	let max = u32::from(samples.iter().copied().max().unwrap_or(0)).max(100);
	let max = max.div_ceil(100) * 100;
	for (fraction, label) in [(0.0, max), (0.5, max / 2), (1.0, 0)] {
		let y = egui::lerp(plot.top()..=plot.bottom(), fraction);
		painter.hline(
			plot.left()..=right,
			y,
			Stroke::new(1.0, colors.muted.gamma_multiply(0.3)),
		);
		painter.text(
			Pos2::new(plot.right(), y),
			Align2::RIGHT_CENTER,
			label.to_string(),
			FontId::proportional(10.0),
			colors.muted,
		);
	}
	let span = samples.len().max(SAMPLES);
	let denom = (span.saturating_sub(1)).max(1) as f32;
	let points: Vec<_> = samples
		.iter()
		.enumerate()
		.map(|(index, &millis)| {
			let x = (span.saturating_sub(samples.len()) + index) as f32 / denom;
			let y = f32::from(millis) / max as f32;
			Pos2::new(
				egui::lerp(plot.left()..=right, x),
				plot.bottom() - y * plot.height(),
			)
		})
		.collect();
	if let [point] = points.as_slice() {
		painter.circle_filled(*point, 2.0, colors.accent);
	} else if points.len() >= 2 {
		painter.add(Shape::line(points, Stroke::new(1.5, colors.accent)));
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn jitter_calculation_tracks_consecutive_rtt_variance_within_window() {
		let mut latency = VoiceLatency::default();
		assert_eq!(latency.jitter_ms(), None);

		latency.push(Duration::from_millis(40));
		assert_eq!(latency.jitter_ms(), Some(0.0));
		assert_eq!(latency.average_ms(), Some(40));

		// Constant RTT -> zero jitter.
		for _ in 0..3 {
			latency.push(Duration::from_millis(40));
		}
		assert_eq!(latency.jitter_ms(), Some(0.0));

		// Alternating [20, 40, 20, 40] -> consecutive diffs are all 20ms.
		let mut alternating = VoiceLatency::default();
		for ms in [20_u64, 40, 20, 40] {
			alternating.push(Duration::from_millis(ms));
		}
		let jitter = alternating.jitter_ms().unwrap();
		assert!(
			(jitter - 20.0).abs() < 0.01,
			"expected 20ms jitter, got {jitter}"
		);
		assert_eq!(alternating.average_ms(), Some(30));

		// Window stays strictly bounded at 24 samples when pushing >24 samples.
		let mut bounded = VoiceLatency::default();
		for i in 0..40_u64 {
			bounded.push(Duration::from_millis(10 + i));
		}
		assert_eq!(bounded.samples().len(), SAMPLES);
		let jitter = bounded.jitter_ms().unwrap();
		assert!(
			(jitter - 1.0).abs() < 0.01,
			"expected 1ms step jitter, got {jitter}"
		);
	}

	#[test]
	fn rtc_endpoint_sanitization_and_debug_summary_redact_secrets_and_tokens() {
		let sanitized = sanitize_rtc_endpoint(
			"wss://user:supersecret@us-west4120.discord.media:443/v8?token=SECRET_VOICE_TOKEN#frag",
		)
		.expect("valid endpoint host");
		assert_eq!(sanitized.host, "us-west4120.discord.media");
		assert_eq!(sanitized.region.as_deref(), Some("US West"));

		assert!(sanitize_rtc_endpoint("   ").is_none());
		assert!(sanitize_rtc_endpoint("bad host/path").is_none());
		assert!(sanitize_rtc_endpoint(&format!("{}.discord.media", "a".repeat(130))).is_none());

		let mut latency = VoiceLatency::default();
		for ms in [30_u64, 34, 32] {
			latency.push(Duration::from_millis(ms));
		}
		let info = RtcConnectionInfo {
			endpoint: Some(
				"wss://secret_user:secret_pass@rotterdam88.discord.media:443/?token=SUPER_SECRET_TOKEN",
			),
			audio_codec: DEFAULT_AUDIO_CODEC,
			video_codec: Some("H264"),
			transport_cipher: DEFAULT_TRANSPORT_CIPHER,
			dave_privacy_code: Some("12345 67890 11111 22222 33333 44444"),
			packet_loss_tenths: Some(5),
		};
		let summary = latency.debug_summary(&info);
		assert!(summary.contains("ping=32 ms (avg 32 ms)"), "{summary}");
		assert!(summary.contains("jitter=3.0 ms"), "{summary}");
		assert!(summary.contains("packet_loss=0.5%"), "{summary}");
		assert!(
			summary.contains("endpoint=rotterdam88.discord.media (Rotterdam)"),
			"{summary}"
		);
		assert!(summary.contains("codec=Opus 48 kHz / H264"), "{summary}");
		assert!(
			summary.contains("encryption=aead_xchacha20_poly1305_rtpsize"),
			"{summary}"
		);
		assert!(summary.contains("dave_enabled=true"), "{summary}");
		// Must never leak credentials, tokens, or raw privacy code into debug export.
		for forbidden in [
			"SUPER_SECRET_TOKEN",
			"secret_user",
			"secret_pass",
			"12345 67890",
		] {
			assert!(
				!summary.contains(forbidden),
				"debug summary leaked forbidden string {forbidden:?}: {summary}"
			);
		}
	}
}
