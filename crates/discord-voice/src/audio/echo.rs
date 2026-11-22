//! Worker-owned speech processing; never runs in device callbacks.
use model::voice_settings::{NoiseSuppression, Processing, VoiceProcessing};
use nnnoiseless::DenoiseState;
use sonora::{
	AudioProcessing, Config, StreamConfig,
	config::{
		AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, NoiseSuppressionLevel,
	},
};
use std::time::{Duration, Instant};

/// 2nd-order Butterworth high-pass biquad at 85 Hz (48 kHz sample rate).
/// Removes desk vibration, spacebar thuds and low-frequency rumble before neural denoising.
#[derive(Clone, Copy, Default)]
struct HighPass85 {
	x1: f32,
	x2: f32,
	y1: f32,
	y2: f32,
}

impl HighPass85 {
	// fc = 85 Hz, fs = 48_000 Hz, Q = 1/sqrt(2)
	const B0: f32 = 0.992_166_9;
	const B1: f32 = -1.984_333_8;
	const B2: f32 = 0.992_166_9;
	const A1: f32 = -1.984_272_2;
	const A2: f32 = 0.984_395_4;

	fn process(&mut self, samples: &mut [f32; 480]) {
		for sample in samples {
			let x0 = *sample;
			let y0 = Self::B0 * x0 + Self::B1 * self.x1 + Self::B2 * self.x2
				- Self::A1 * self.y1
				- Self::A2 * self.y2;
			self.x2 = self.x1;
			self.x1 = x0;
			self.y2 = self.y1;
			self.y1 = if y0.is_finite() { y0 } else { 0.0 };
			*sample = self.y1.clamp(-1.0, 1.0);
		}
	}
}

#[derive(Clone, Copy)]
struct LookaheadSlot {
	samples: [f32; 480],
	vad: f32,
	post_rms: f32,
	retention: f32,
	impulsive: bool,
}

impl Default for LookaheadSlot {
	fn default() -> Self {
		Self {
			samples: [0.0; 480],
			vad: 0.0,
			post_rms: 0.0,
			retention: 0.0,
			impulsive: false,
		}
	}
}

/// Bounded 30 ms (3-frame) lookahead neural speech isolator driven by RNNoise `vad_prob`.
/// Rejects isolated mechanical keyboard impulses and stationary room noise without clipping speech.
struct NeuralGate {
	ring: [LookaheadSlot; 3],
	hold: u8,
	impulse_refractory: u8,
	noise_rms: f32,
	gain: f32,
}

impl Default for NeuralGate {
	fn default() -> Self {
		Self {
			ring: [LookaheadSlot::default(); 3],
			hold: 0,
			impulse_refractory: 0,
			noise_rms: 0.001,
			gain: 0.0,
		}
	}
}

struct GateTuning {
	onset_vad: f32,
	peak_vad: f32,
	sustain_vad: f32,
	min_speech_rms: f32,
	min_retention: f32,
	snr_linear: f32,
	required_frames: u8,
	hangover_frames: u8,
	floor: f32,
	max_crest: f32,
}

impl GateTuning {
	fn for_level(level: u8) -> Self {
		match level {
			1 => Self {
				onset_vad: 0.42,
				peak_vad: 0.55,
				sustain_vad: 0.20,
				min_speech_rms: 0.0012, // ~-58 dBFS
				min_retention: 0.20,
				snr_linear: 2.0, // +6 dB above denoised room floor
				required_frames: 2,
				hangover_frames: 34, // 340 ms
				floor: 0.002,
				max_crest: 5.5,
			},
			2 => Self {
				onset_vad: 0.50,
				peak_vad: 0.68,
				sustain_vad: 0.25,
				min_speech_rms: 0.0018, // ~-55 dBFS
				min_retention: 0.28,
				snr_linear: 2.4, // ~+7.6 dB above denoised room floor
				required_frames: 2,
				hangover_frames: 28, // 280 ms
				floor: 0.0,
				max_crest: 4.4,
			},
			_ => Self {
				onset_vad: 0.60,
				peak_vad: 0.78,
				sustain_vad: 0.32,
				min_speech_rms: 0.0025, // ~-52 dBFS
				min_retention: 0.35,
				snr_linear: 3.0, // ~+9.5 dB above denoised room floor
				required_frames: 3,
				hangover_frames: 22, // 220 ms
				floor: 0.0,
				max_crest: 3.9,
			},
		}
	}
}

fn rms_and_crest(frame: &[f32; 480]) -> (f32, f32) {
	let (sum_sq, peak) = frame.iter().fold((0.0_f32, 0.0_f32), |(sum, peak), &s| {
		(sum + s * s, peak.max(s.abs()))
	});
	let rms = (sum_sq / 480.0).sqrt();
	let crest = if rms > 1e-5 { peak / rms } else { 0.0 };
	(rms, crest)
}

impl NeuralGate {
	fn process(
		&mut self,
		frame: &mut [f32; 480],
		pre_rms: f32,
		pre_crest: f32,
		vad: f32,
		level: u8,
	) -> bool {
		let tuning = GateTuning::for_level(level);
		let (post_rms, post_crest) = rms_and_crest(frame);
		let crest = pre_crest.max(post_crest);
		let retention = if pre_rms > 1e-5 {
			(post_rms / pre_rms).clamp(0.0, 2.0)
		} else {
			0.0
		};
		let vad = if vad.is_finite() {
			vad.clamp(0.0, 1.0)
		} else {
			0.0
		};
		let impulsive = crest > tuning.max_crest;
		let current = LookaheadSlot {
			samples: *frame,
			vad,
			post_rms,
			retention,
			impulsive,
		};

		if impulsive && self.hold == 0 {
			// Suppress closed-gate false onsets while AEC/RNNoise overlap decays after a click.
			self.impulse_refractory = 5;
		} else {
			self.impulse_refractory = self.impulse_refractory.saturating_sub(1);
		}

		// Track stationary denoised background noise floor only while closed and non-impulsive.
		if self.hold == 0 && !impulsive && self.impulse_refractory == 0 && post_rms < 0.02 {
			let alpha = if post_rms < self.noise_rms {
				0.08
			} else {
				0.025
			};
			self.noise_rms =
				(self.noise_rms * (1.0 - alpha) + post_rms * alpha).clamp(0.0004, 0.012);
		}

		let speech_rms_floor = (self.noise_rms * tuning.snr_linear).max(tuning.min_speech_rms);
		let window = [&self.ring[0], &self.ring[1], &self.ring[2], &current];
		let mut run = 0u8;
		let mut max_run = 0u8;
		let mut run_peak = 0.0_f32;
		let mut best_peak = 0.0_f32;
		for slot in window {
			let voiced = !slot.impulsive
				&& slot.vad >= tuning.onset_vad
				&& slot.post_rms >= speech_rms_floor
				&& slot.retention >= tuning.min_retention;
			if voiced {
				run += 1;
				run_peak = run_peak.max(slot.vad);
				if run > max_run {
					max_run = run;
					best_peak = run_peak;
				} else if run == max_run {
					best_peak = best_peak.max(run_peak);
				}
			} else {
				run = 0;
				run_peak = 0.0;
			}
		}
		let onset = self.impulse_refractory == 0
			&& max_run >= tuning.required_frames
			&& best_peak >= tuning.peak_vad;

		if self.hold == 0 {
			if onset {
				self.hold = tuning.hangover_frames;
			}
		} else if window.iter().any(|slot| {
			!slot.impulsive
				&& slot.vad >= tuning.sustain_vad
				&& slot.post_rms >= (self.noise_rms * 1.5).max(tuning.min_speech_rms * 0.5)
		}) {
			self.hold = tuning.hangover_frames;
		} else {
			self.hold = self.hold.saturating_sub(1);
		}

		let mut out = self.ring[0].samples;
		self.ring[0] = self.ring[1];
		self.ring[1] = self.ring[2];
		self.ring[2] = current;

		let open = self.hold > 0;
		for sample in &mut out {
			self.gain = (self.gain
				+ if open {
					1.0 / 144.0 // 3 ms click-free attack
				} else {
					-1.0 / 1920.0 // 40 ms smooth release
				})
			.clamp(tuning.floor, 1.0);
			*sample *= self.gain;
		}
		*frame = out;
		open || self.gain > tuning.floor + 1e-4
	}
}

pub struct Echo {
	processor: AudioProcessing,
	gain: Option<AudioProcessing>,
	noise: Option<Box<DenoiseState<'static>>>,
	hpf: HighPass85,
	neural_gate: NeuralGate,
	last_speech: Option<bool>,
	settings: Processing,
}

fn processor(config: Config) -> AudioProcessing {
	AudioProcessing::builder()
		.config(config)
		.capture_config(StreamConfig::new(48_000, 1))
		.render_config(StreamConfig::new(48_000, 1))
		.build()
}
fn noise_state() -> Box<DenoiseState<'static>> {
	let mut noise = DenoiseState::new();
	noise.process_frame(&mut [0.0; 480], &[0.0; 480]);
	noise
}
impl Echo {
	pub fn new() -> Self {
		Self {
			processor: processor(Config {
				echo_canceller: Some(EchoCanceller::default()),
				..Default::default()
			}),
			gain: None,
			noise: None,
			hpf: HighPass85::default(),
			neural_gate: NeuralGate::default(),
			last_speech: None,
			settings: VoiceProcessing::from_legacy(false).effective(),
		}
	}

	/// Neural speech presence reported by the last `capture()` call when RNNoise is active.
	pub fn last_speech(&self) -> Option<bool> {
		self.last_speech
	}

	pub fn configure(&mut self, settings: Processing) -> Result<(), &'static str> {
		if !settings.is_valid() {
			return Err("Invalid microphone processing settings");
		}
		if settings == self.settings {
			return Ok(());
		}
		if settings.suppression == NoiseSuppression::RnNoise {
			if self.noise.is_none() {
				self.noise = Some(noise_state());
				self.hpf = HighPass85::default();
				self.neural_gate = NeuralGate::default();
			} else if settings.suppression_level != self.settings.suppression_level {
				self.neural_gate = NeuralGate::default();
			}
		} else {
			self.noise = None;
			self.hpf = HighPass85::default();
			self.neural_gate = NeuralGate::default();
			self.last_speech = None;
		}
		let old_webrtc = self.settings.suppression == NoiseSuppression::WebRtc;
		let new_webrtc = settings.suppression == NoiseSuppression::WebRtc;
		if settings.echo_cancellation != self.settings.echo_cancellation
			|| new_webrtc != old_webrtc
			|| (new_webrtc && settings.suppression_level != self.settings.suppression_level)
		{
			self.processor.apply_config(Config {
				high_pass_filter: new_webrtc.then(HighPassFilter::default),
				echo_canceller: settings.echo_cancellation.then(EchoCanceller::default),
				noise_suppression: new_webrtc.then(|| sonora::config::NoiseSuppression {
					level: match settings.suppression_level {
						0 => NoiseSuppressionLevel::Low,
						1 => NoiseSuppressionLevel::Moderate,
						2 => NoiseSuppressionLevel::High,
						_ => NoiseSuppressionLevel::VeryHigh,
					},
					..Default::default()
				}),
				..Default::default()
			});
		}
		if settings.automatic_gain && self.gain.is_none() {
			// Digital-only AGC runs after denoising and neural gating so keyboard clicks
			// and background silence are never amplified.
			self.gain = Some(processor(Config {
				gain_controller2: Some(GainController2 {
					adaptive_digital: Some(AdaptiveDigital {
						max_gain_db: 18.0,
						initial_gain_db: 0.0,
						max_output_noise_level_dbfs: -65.0,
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

	pub fn reset(&mut self) {
		let config = StreamConfig::new(48_000, 1);
		self.processor.initialize(config, config, config, config);
		if let Some(gain) = &mut self.gain {
			gain.initialize(config, config, config, config);
		}
		if self.noise.is_some() {
			self.noise = Some(noise_state());
		}
		self.hpf = HighPass85::default();
		self.neural_gate = NeuralGate::default();
		self.last_speech = None;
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
		let mut noise_time = Duration::ZERO;
		let mut any_speech = false;
		let use_neural_gate = self.noise.is_some() && self.settings.suppression_level >= 1;
		for chunk in frame.as_chunks_mut::<480>().0 {
			let mut output = *chunk;
			if self.settings.echo_cancellation
				|| self.settings.suppression == NoiseSuppression::WebRtc
			{
				self.processor
					.set_stream_delay_ms(0)
					.map_err(|_| "Echo cancellation delay is invalid")?;
				self.processor
					.process_capture_f32(&[chunk], &mut [&mut output])
					.map_err(|_| "Microphone processing failed")?;
			}
			if let Some(noise) = &mut self.noise {
				let start = time_noise.then(Instant::now);
				let (pre_rms, pre_crest) = if use_neural_gate {
					self.hpf.process(&mut output);
					rms_and_crest(&output)
				} else {
					(0.0, 0.0)
				};
				let input = output.map(|s| (s * 32768.0).clamp(-32768.0, 32767.0));
				let vad_prob = noise.process_frame(&mut output, &input);
				for sample in &mut output {
					*sample = (*sample / 32768.0).clamp(-1.0, 1.0);
				}
				if use_neural_gate {
					any_speech |= self.neural_gate.process(
						&mut output,
						pre_rms,
						pre_crest,
						vad_prob,
						self.settings.suppression_level,
					);
				} else {
					any_speech |= vad_prob >= 0.35;
				}
				if let Some(start) = start {
					noise_time += start.elapsed();
				}
			}
			chunk.copy_from_slice(&output);
		}
		self.last_speech = self.noise.is_some().then_some(any_speech);
		if let Some(gain) = &mut self.gain
			&& (!use_neural_gate || any_speech)
		{
			for chunk in frame.as_chunks_mut::<480>().0 {
				let mut output = [0.0; 480];
				gain.process_capture_f32(&[chunk], &mut [&mut output])
					.map_err(|_| "Automatic gain processing failed")?;
				chunk.copy_from_slice(&output);
			}
		}
		for sample in frame {
			*sample = if sample.is_finite() {
				sample.clamp(-1.0, 1.0)
			} else {
				0.0
			};
		}
		Ok(noise_time)
	}
}
