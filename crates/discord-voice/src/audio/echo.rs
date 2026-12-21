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

pub struct Echo {
	processor: AudioProcessing,
	gain: Option<AudioProcessing>,
	suppressor: Option<NoiseSuppressor>,
	settings: Processing,
	telemetry: VoiceTelemetry,
	stream_delay_ms: i32,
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
	}

	pub fn telemetry(&self) -> VoiceTelemetry {
		self.telemetry
	}

	pub fn render(&mut self, frame: &[f32; 960]) -> Result<(), &'static str> {
		if !self.settings.echo_cancellation {
			return Ok(());
		}
		let mut output = [0.0; 480];
		for chunk in frame.as_chunks::<480>().0 {
			self.processor
				.process_render_f32(&[chunk], &mut [&mut output])
				.map_err(|_| "Echo cancellation could not process speaker audio")?;
		}
		Ok(())
	}

	pub fn capture(
		&mut self,
		frame: &mut [f32; 960],
		time_noise: bool,
	) -> Result<Duration, &'static str> {
		for sample in frame.iter_mut() {
			*sample = if sample.is_finite() {
				sample.clamp(-1.0, 1.0)
			} else {
				0.0
			};
		}
		let raw_input_db = rms_db(frame);
		let mut noise_time = Duration::ZERO;
		let mut combined_telemetry: Option<FrameTelemetry> = None;
		let run_webrtc = self.settings.echo_cancellation
			|| self.settings.suppression == NoiseSuppression::WebRtc;

		for chunk in frame.as_chunks_mut::<480>().0 {
			if run_webrtc {
				let mut output = *chunk;
				self.processor
					.set_stream_delay_ms(self.stream_delay_ms)
					.map_err(|_| "Echo cancellation delay is invalid")?;
				self.processor
					.process_capture_f32(&[chunk], &mut [&mut output])
					.map_err(|_| "Microphone processing failed")?;
				chunk.copy_from_slice(&output);
			}
			if self.suppressor.is_some()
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
		if self.suppressor.is_none()
			&& let Some(gain) = &mut self.gain
		{
			for chunk in frame.as_chunks_mut::<480>().0 {
				let mut output = [0.0; 480];
				gain.process_capture_f32(&[chunk], &mut [&mut output])
					.map_err(|_| "Automatic gain processing failed")?;
				chunk.copy_from_slice(&output);
			}
		}
		for sample in frame.iter_mut() {
			*sample = if sample.is_finite() {
				sample.clamp(-1.0, 1.0)
			} else {
				0.0
			};
		}
		let output_db = rms_db(frame);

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

#[cfg(test)]
mod tests {
	use super::*;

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
