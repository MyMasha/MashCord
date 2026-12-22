//! Worker-owned speech processing; never runs in device callbacks.
use mashcord_noise_suppressor::{
	FrameTelemetry, NoiseSuppressor, SuppressorConfig, SuppressorMode, rms_db,
};
use model::voice_settings::{NoiseSuppression, Processing, VoiceProcessing, VoiceTelemetry};
use sonora::{
	AudioProcessing, Config, StreamConfig,
	config::{AdaptiveDigital, EchoCanceller, GainController2, NoiseSuppressionLevel},
};
use std::time::{Duration, Instant};

/// Input RMS threshold (dBFS) at or below which audio is treated as digital silence.
const DIGITAL_SILENCE_DB: f32 = -80.0;
/// Mean-square threshold matching `-80.0 dBFS` (`10^(-80/10) = 1e-8`).
const DIGITAL_SILENCE_MS: f32 = 1e-8;
/// Consecutive silent 10 ms capture frames (`100 ms`) before skipping `sonora` AEC3/NS capture DSP.
const CAPTURE_SILENCE_10MS_FRAMES: u16 = 10;
/// Consecutive silent 20 ms render frames (`500 ms` > AEC3 tail) before skipping `sonora` render DSP.
const RENDER_SILENCE_20MS_FRAMES: u16 = 25;

pub struct Echo {
	processor: AudioProcessing,
	gain: Option<AudioProcessing>,
	suppressor: Option<NoiseSuppressor>,
	settings: Processing,
	telemetry: VoiceTelemetry,
	stream_delay_ms: i32,
	render_silent_frames: u16,
	capture_silent_10ms_frames: u16,
	#[cfg(test)]
	render_dsp_calls: u64,
	#[cfg(test)]
	capture_dsp_calls: u64,
}

fn processor(config: Config) -> AudioProcessing {
	AudioProcessing::builder()
		.config(config)
		.capture_config(StreamConfig::new(48_000, 1))
		.render_config(StreamConfig::new(48_000, 1))
		.build()
}

fn suppressor_config(settings: Processing) -> Option<SuppressorConfig> {
	let mode = match settings.suppression {
		NoiseSuppression::RnNoise => SuppressorMode::Balanced,
		NoiseSuppression::DeepFilter => SuppressorMode::Maximum,
		NoiseSuppression::Studio => SuppressorMode::Studio,
		NoiseSuppression::Off | NoiseSuppression::WebRtc => return None,
	};
	Some(SuppressorConfig {
		mode,
		attenuation_limit_db: f32::from(settings.attenuation_limit_db.clamp(6, 100)),
		// Digital AGC2 is handled explicitly below when `settings.automatic_gain` is on;
		// keep the built-in `-1 dBFS` soft peak limiter active while avoiding double AGC.
		soft_agc: false,
		..SuppressorConfig::default()
	})
}

impl Echo {
	pub fn new() -> Self {
		Self {
			processor: processor(Config {
				echo_canceller: Some(EchoCanceller::default()),
				..Default::default()
			}),
			gain: None,
			suppressor: None,
			settings: VoiceProcessing::from_legacy(false).effective(),
			telemetry: VoiceTelemetry::default(),
			stream_delay_ms: 0,
			render_silent_frames: RENDER_SILENCE_20MS_FRAMES,
			capture_silent_10ms_frames: 0,
			#[cfg(test)]
			render_dsp_calls: 0,
			#[cfg(test)]
			capture_dsp_calls: 0,
		}
	}

	pub fn has_deep_filter(&self) -> bool {
		matches!(
			self.settings.suppression,
			NoiseSuppression::DeepFilter | NoiseSuppression::Studio
		) && self.suppressor.is_some()
	}

	pub fn has_neural_suppressor(&self) -> bool {
		self.suppressor.is_some()
	}

	pub fn set_stream_delay_ms(&mut self, delay_ms: u32) {
		self.stream_delay_ms = delay_ms.min(500) as i32;
	}

	pub fn configure(&mut self, settings: Processing) -> Result<(), &'static str> {
		if !settings.is_valid() {
			return Err("Invalid microphone processing settings");
		}
		if settings == self.settings {
			return Ok(());
		}
		if let Some(cfg) = suppressor_config(settings) {
			if let Some(suppressor) = &mut self.suppressor {
				suppressor.configure(cfg)?;
			} else {
				self.suppressor = Some(NoiseSuppressor::new(cfg)?);
			}
		} else {
			self.suppressor = None;
		}
		if settings.echo_cancellation != self.settings.echo_cancellation
			|| (settings.suppression == NoiseSuppression::WebRtc)
				!= (self.settings.suppression == NoiseSuppression::WebRtc)
			|| settings.suppression_level != self.settings.suppression_level
		{
			self.processor.apply_config(Config {
				echo_canceller: settings.echo_cancellation.then(EchoCanceller::default),
				noise_suppression: (settings.suppression == NoiseSuppression::WebRtc).then(|| {
					sonora::config::NoiseSuppression {
						level: match settings.suppression_level {
							0 => NoiseSuppressionLevel::Low,
							1 => NoiseSuppressionLevel::Moderate,
							2 => NoiseSuppressionLevel::High,
							_ => NoiseSuppressionLevel::VeryHigh,
						},
						..Default::default()
					}
				}),
				..Default::default()
			});
			self.capture_silent_10ms_frames = 0;
		}
		if settings.automatic_gain && self.gain.is_none() {
			// Digital-only AGC runs BEFORE neural suppression + lookahead gating (so it never
			// amplifies post-gate pauses back up into Opus); for WebRTC/Off it runs after WebRTC.
			// It never changes OS mic gain.
			self.gain = Some(processor(Config {
				gain_controller2: Some(GainController2 {
					adaptive_digital: Some(AdaptiveDigital {
						max_gain_db: 20.0,
						initial_gain_db: 0.0,
						..Default::default()
					}),
					..Default::default()
				}),
				..Default::default()
			}));
		} else if !settings.automatic_gain {
			self.gain = None;
		}
		self.settings = settings;
		Ok(())
	}

	/// Full reset discarding learned room noise-floor calibration (for microphone device changes
	/// or deterministic offline verification).
	pub fn reset(&mut self) {
		let config = StreamConfig::new(48_000, 1);
		self.processor.initialize(config, config, config, config);
		if let Some(gain) = &mut self.gain {
			gain.initialize(config, config, config, config);
		}
		if let Some(suppressor) = &mut self.suppressor {
			let _ = suppressor.reset();
		}
		self.telemetry = VoiceTelemetry::default();
		self.render_silent_frames = RENDER_SILENCE_20MS_FRAMES;
		self.capture_silent_10ms_frames = 0;
	}

	/// Resets transient AEC/AGC/STFT rolling state on unmute, PTT resume, or overrun while
	/// preserving the learned ambient noise-floor calibration and avoiding DeepFilterNet3 reload.
	pub fn reset_stream_state(&mut self) {
		let config = StreamConfig::new(48_000, 1);
		self.processor.initialize(config, config, config, config);
		if let Some(gain) = &mut self.gain {
			gain.initialize(config, config, config, config);
		}
		if let Some(suppressor) = &mut self.suppressor {
			let _ = suppressor.reset_stream_state();
			let current = suppressor.telemetry();
			self.telemetry = VoiceTelemetry {
				noise_floor_db: current.noise_floor_db,
				calibrated: current.calibrated,
				..VoiceTelemetry::default()
			};
		} else {
			self.telemetry = VoiceTelemetry::default();
		}
		self.render_silent_frames = RENDER_SILENCE_20MS_FRAMES;
		self.capture_silent_10ms_frames = 0;
	}

	pub fn telemetry(&self) -> VoiceTelemetry {
		self.telemetry
	}

	pub fn render(&mut self, frame: &[f32; 960]) -> Result<(), &'static str> {
		if !self.settings.echo_cancellation {
			return Ok(());
		}
		if frame_is_digital_silence(frame) {
			if self.render_silent_frames >= RENDER_SILENCE_20MS_FRAMES {
				return Ok(());
			}
			self.render_silent_frames = self.render_silent_frames.saturating_add(1);
		} else {
			self.render_silent_frames = 0;
		}
		let mut output = [0.0; 480];
		for chunk in frame.as_chunks::<480>().0 {
			self.processor
				.process_render_f32(&[chunk], &mut [&mut output])
				.map_err(|_| "Echo cancellation could not process speaker audio")?;
			#[cfg(test)]
			{
				self.render_dsp_calls += 1;
			}
		}
		Ok(())
	}

	pub fn capture(
		&mut self,
		frame: &mut [f32; 960],
		time_noise: bool,
	) -> Result<Duration, &'static str> {
		let chunk_ms = sanitize_and_chunk_ms(frame);
		let raw_input_db = mean_square_to_db(0.5 * (chunk_ms[0] + chunk_ms[1]));
		let mut noise_time = Duration::ZERO;
		let mut combined_telemetry: Option<FrameTelemetry> = None;
		let mut suppressor_out_db = [-100.0_f32; 2];
		let run_webrtc = self.settings.echo_cancellation
			|| self.settings.suppression == NoiseSuppression::WebRtc;
		let render_silent = !self.settings.echo_cancellation
			|| self.render_silent_frames >= RENDER_SILENCE_20MS_FRAMES;

		for (idx, chunk) in frame.as_chunks_mut::<480>().0.iter_mut().enumerate() {
			let chunk_db = mean_square_to_db(chunk_ms[idx]);
			if chunk_db <= DIGITAL_SILENCE_DB {
				self.capture_silent_10ms_frames = self.capture_silent_10ms_frames.saturating_add(1);
			} else {
				self.capture_silent_10ms_frames = 0;
			}
			let skip_sonora =
				render_silent && self.capture_silent_10ms_frames >= CAPTURE_SILENCE_10MS_FRAMES;

			if run_webrtc {
				if skip_sonora {
					if self.suppressor.is_none()
						&& self.settings.suppression == NoiseSuppression::WebRtc
					{
						chunk.fill(0.0);
					}
				} else {
					let mut output = *chunk;
					self.processor
						.set_stream_delay_ms(self.stream_delay_ms)
						.map_err(|_| "Echo cancellation delay is invalid")?;
					self.processor
						.process_capture_f32(&[chunk], &mut [&mut output])
						.map_err(|_| "Microphone processing failed")?;
					chunk.copy_from_slice(&output);
					#[cfg(test)]
					{
						self.capture_dsp_calls += 1;
					}
				}
			}
			if self.suppressor.is_some()
				&& !skip_sonora
				&& let Some(gain) = &mut self.gain
			{
				let mut output = [0.0; 480];
				gain.process_capture_f32(&[chunk], &mut [&mut output])
					.map_err(|_| "Automatic gain processing failed")?;
				chunk.copy_from_slice(&output);
			}
			if let Some(suppressor) = &mut self.suppressor {
				let start = time_noise.then(Instant::now);
				let stats = suppressor.process_frame(chunk)?;
				if let Some(start) = start {
					noise_time += start.elapsed();
				}
				suppressor_out_db[idx] = stats.output_db;
				combined_telemetry = Some(match combined_telemetry {
					Some(prev) => FrameTelemetry {
						input_db: prev.input_db.max(stats.input_db),
						output_db: prev.output_db.max(stats.output_db),
						reduction_db: (prev.reduction_db + stats.reduction_db) * 0.5,
						noise_floor_db: stats.noise_floor_db,
						lsnr_db: (prev.lsnr_db + stats.lsnr_db) * 0.5,
						speech_active: prev.speech_active || stats.speech_active,
						calibrated: prev.calibrated || stats.calibrated,
					},
					None => stats,
				});
			}
		}
		let post_denoise_db = if self.settings.suppression == NoiseSuppression::WebRtc {
			rms_db(frame)
		} else {
			raw_input_db
		};
		let skip_post_gain =
			render_silent && self.capture_silent_10ms_frames >= CAPTURE_SILENCE_10MS_FRAMES;
		if self.suppressor.is_none()
			&& !skip_post_gain
			&& let Some(gain) = &mut self.gain
		{
			for chunk in frame.as_chunks_mut::<480>().0 {
				let mut output = [0.0; 480];
				gain.process_capture_f32(&[chunk], &mut [&mut output])
					.map_err(|_| "Automatic gain processing failed")?;
				chunk.copy_from_slice(&output);
			}
		}
		// `NoiseSuppressor::process_frame` already sanitizes every sample to finite `[-1.0, 1.0]`
		// and reports exact per-10ms `output_db`; reuse those directly to avoid redundant scans.
		let output_db = if combined_telemetry.is_some() {
			if suppressor_out_db[0] <= -99.999 && suppressor_out_db[1] <= -99.999 {
				-100.0
			} else {
				let ms0 = 10.0_f32.powf(suppressor_out_db[0] * 0.1);
				let ms1 = 10.0_f32.powf(suppressor_out_db[1] * 0.1);
				mean_square_to_db(0.5 * (ms0 + ms1))
			}
		} else {
			let out_ms = sanitize_and_chunk_ms(frame);
			mean_square_to_db(0.5 * (out_ms[0] + out_ms[1]))
		};

		self.telemetry = if let Some(stats) = combined_telemetry {
			VoiceTelemetry {
				input_db: raw_input_db,
				output_db,
				reduction_db: stats.reduction_db,
				noise_floor_db: stats.noise_floor_db,
				speech_active: stats.speech_active,
				calibrated: stats.calibrated,
			}
		} else {
			let reduction_db = if self.settings.suppression == NoiseSuppression::WebRtc {
				(raw_input_db - post_denoise_db).clamp(0.0, 60.0)
			} else {
				0.0
			};
			VoiceTelemetry {
				input_db: raw_input_db,
				output_db,
				reduction_db,
				noise_floor_db: -60.0,
				speech_active: output_db > -55.0,
				calibrated: false,
			}
		};

		Ok(noise_time)
	}
}

#[inline]
fn mean_square_to_db(mean_square: f32) -> f32 {
	(10.0 * mean_square.max(1e-10).log10()).clamp(-100.0, 0.0)
}

#[inline]
fn sanitize_and_chunk_ms(frame: &mut [f32; 960]) -> [f32; 2] {
	let mut out = [0.0_f32; 2];
	for (slot, chunk) in out
		.iter_mut()
		.zip(frame.as_chunks_mut::<480>().0.iter_mut())
	{
		let mut acc = [0.0_f32; 8];
		for lane in chunk.as_chunks_mut::<8>().0 {
			for (a, s) in acc.iter_mut().zip(lane.iter_mut()) {
				let clean = if s.is_finite() {
					s.clamp(-1.0, 1.0)
				} else {
					0.0
				};
				*s = clean;
				*a += clean * clean;
			}
		}
		let energy = (acc[0] + acc[4]) + (acc[1] + acc[5]) + (acc[2] + acc[6]) + (acc[3] + acc[7]);
		*slot = energy * (1.0 / 480.0);
	}
	out
}

#[inline]
fn frame_is_digital_silence(frame: &[f32; 960]) -> bool {
	let mut acc = [0.0_f32; 8];
	for lane in frame.as_chunks::<8>().0 {
		for (a, &s) in acc.iter_mut().zip(lane.iter()) {
			if s.is_finite() {
				let c = s.clamp(-1.0, 1.0);
				*a += c * c;
			}
		}
	}
	let energy = (acc[0] + acc[4]) + (acc[1] + acc[5]) + (acc[2] + acc[6]) + (acc[3] + acc[7]);
	energy * (1.0 / 960.0) <= DIGITAL_SILENCE_MS
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn digital_silence_skips_sonora_aec3_and_wakes_immediately_on_audio() {
		let mut echo = Echo::new();
		echo.configure(Processing {
			suppression: NoiseSuppression::DeepFilter,
			echo_cancellation: true,
			automatic_gain: false,
			..Processing::default()
		})
		.expect("configure aec3 + deepfilter");

		// Fresh Echo starts with silent render; feeding silent render skips AEC3 render DSP.
		for _ in 0..10 {
			echo.render(&[0.0; 960]).expect("silent render");
		}
		assert_eq!(echo.render_dsp_calls, 0);

		// First 5 x 20 ms (= 10 x 10 ms) silent capture frames prime/flush, then AEC3 capture sleeps.
		for _ in 0..5 {
			let mut sil = [0.0_f32; 960];
			echo.capture(&mut sil, false).expect("prime silence");
		}
		let calls_after_prime = echo.capture_dsp_calls;
		assert!(calls_after_prime <= 10);

		for _ in 0..20 {
			let mut sil = [0.0_f32; 960];
			echo.capture(&mut sil, false).expect("sleep silence");
			assert_eq!(sil, [0.0; 960]);
			assert_eq!(echo.telemetry().output_db, -100.0);
			assert!(!echo.telemetry().speech_active);
		}
		assert_eq!(
			echo.capture_dsp_calls, calls_after_prime,
			"AEC3 capture DSP must stay asleep during digital silence with silent render"
		);

		// Active remote speaker audio wakes BOTH render and capture AEC3 immediately.
		let remote: [f32; 960] = std::array::from_fn(|i| (i as f32 * 0.05).sin() * 0.25);
		echo.render(&remote).expect("remote audio render");
		assert_eq!(echo.render_dsp_calls, 2);
		let mut sil = [0.0_f32; 960];
		echo.capture(&mut sil, false)
			.expect("capture while remote plays");
		assert_eq!(
			echo.capture_dsp_calls,
			calls_after_prime + 2,
			"AEC3 capture must run whenever remote render audio is active"
		);

		// After 25 consecutive silent 20 ms render frames (500 ms tail), render goes back to sleep.
		for _ in 0..RENDER_SILENCE_20MS_FRAMES {
			echo.render(&[0.0; 960]).expect("drain render tail");
		}
		let render_after_drain = echo.render_dsp_calls;
		for _ in 0..10 {
			echo.render(&[0.0; 960]).expect("settled silent render");
		}
		assert_eq!(echo.render_dsp_calls, render_after_drain);

		// Speech onset on capture wakes AEC3 capture immediately on the very first frame.
		let capture_before_speech = echo.capture_dsp_calls;
		let mut speech: [f32; 960] = std::array::from_fn(|i| (i as f32 * 0.04).sin() * 0.3);
		echo.capture(&mut speech, false).expect("speech wake");
		assert_eq!(echo.capture_dsp_calls, capture_before_speech + 2);
		assert!(speech.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
	}

	#[test]
	fn studio_activates_deep_filter_and_agc_runs_before_noise_gate() {
		let mut echo = Echo::new();
		echo.configure(Processing {
			suppression: NoiseSuppression::Studio,
			attenuation_limit_db: 100,
			echo_cancellation: false,
			automatic_gain: true,
			..Processing::default()
		})
		.expect("configure studio + agc");
		assert!(echo.has_deep_filter());
		assert!(echo.has_neural_suppressor());

		// Feed 40 frames (800 ms) of quiet -58 dBFS room hiss with AGC2 enabled:
		// because NoiseSuppressor + LookaheadVoiceGate run AFTER GainController2, pauses must stay
		// crushed well below -65 dBFS instead of being amplified back up by AGC2.
		let mut lcg: u32 = 0x1357_9BDF;
		let mut last_out_db = 0.0_f32;
		for _ in 0..40 {
			let mut frame: [f32; 960] = std::array::from_fn(|_| {
				lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
				let white = ((lcg >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0;
				white * 0.002
			});
			echo.capture(&mut frame, false).expect("capture hiss");
			last_out_db = rms_db(&frame);
		}
		assert!(
			last_out_db < -65.0,
			"AGC2 must not amplify post-gate silence/hiss back up (got {last_out_db:.1} dBFS)"
		);
	}
}
