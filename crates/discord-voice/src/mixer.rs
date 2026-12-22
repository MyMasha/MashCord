//! One bounded decoder and reorder window per authenticated remote speaker.
use crate::{
	Frame,
	crypto::MAX_PARTICIPANTS,
	jitter::{Jitter, PopResult},
};
use opus2::{Channels, Decoder};

/// Hard ceiling for per-user playback volume boost (500% = 5.0x linear gain).
pub const MAX_USER_VOLUME_PERCENT: u16 = model::power_modules::MAX_VOLUME_BOOSTER_PERCENT;

/// Smooth C1-continuous soft-knee limiter above `0.9` amplitude (`tanh` saturation).
/// Preserves samples within `[-0.9, 0.9]` untouched and smoothly bounds boosted peaks to `[-1.0, 1.0]`
/// without harsh digital clipping.
#[inline]
pub fn soft_limit_sample(sample: f32) -> f32 {
	crate::presentation::soft_limit_sample(sample)
}

/// Consecutive empty jitter pops exceeding `Jitter`'s max priming target (`6` frames) before
/// marking a speaker idle until the next incoming RTP packet.
const IDLE_EMPTY_STREAK: u8 = 8;

struct Speaker {
	user: u64,
	ssrc: u32,
	decoder: Decoder,
	jitter: Jitter,
	pcm: Box<[f32; 5760]>,
	offset: usize,
	length: usize,
	activity: u8,
	jitter_active: bool,
	empty_streak: u8,
}
#[derive(Default)]
pub(crate) struct Mixer {
	speakers: Vec<Speaker>,
}
impl Mixer {
	pub fn announce(&mut self, user: u64, ssrc: u32) -> Result<(), &'static str> {
		if self
			.speakers
			.iter()
			.any(|s| s.ssrc == ssrc && s.user != user)
		{
			return Err("Voice SSRC belongs to another participant");
		}
		if self
			.speakers
			.iter()
			.any(|s| s.user == user && s.ssrc == ssrc)
		{
			return Ok(());
		}
		self.remove(user);
		if self.speakers.len() >= MAX_PARTICIPANTS - 1 {
			return Err("Voice decoder budget exceeded");
		}
		self.speakers.push(Speaker {
			user,
			ssrc,
			decoder: Decoder::new(48_000, Channels::Mono)
				.map_err(|_| "Opus decoder initialization failed")?,
			jitter: Jitter::default(),
			pcm: Box::new([0.0; 5760]),
			offset: 0,
			length: 0,
			activity: 0,
			jitter_active: false,
			empty_streak: 0,
		});
		Ok(())
	}
	pub fn remove(&mut self, user: u64) {
		self.speakers.retain(|s| s.user != user);
	}
	pub fn user(&self, ssrc: u32) -> Option<u64> {
		self.speakers
			.iter()
			.find(|s| s.ssrc == ssrc)
			.map(|s| s.user)
	}
	pub fn push(&mut self, ssrc: u32, sequence: u16, opus: Vec<u8>) {
		if let Some(speaker) = self.speakers.iter_mut().find(|s| s.ssrc == ssrc) {
			speaker.jitter.push(sequence, opus);
			speaker.jitter_active = true;
			speaker.empty_streak = 0;
		}
	}
	pub fn clear(&mut self) {
		for speaker in &mut self.speakers {
			speaker.jitter.clear();
			speaker.pcm.fill(0.0);
			speaker.offset = 0;
			speaker.length = 0;
			speaker.activity = 0;
			speaker.jitter_active = false;
			speaker.empty_streak = 0;
		}
	}
	pub fn speaking(&self) -> impl Iterator<Item = u64> + '_ {
		self.speakers
			.iter()
			.filter(|s| s.activity > 0)
			.map(|s| s.user)
	}
	/// Mix one 20ms frame, preserving up to 120ms packets without bursting playback queues.
	#[cfg(test)]
	pub fn pop(&mut self) -> (Option<Frame>, bool) {
		self.pop_with_volumes(&[])
	}
	pub fn pop_with_volumes(&mut self, volumes: &[(u64, u16)]) -> (Option<Frame>, bool) {
		if self.speakers.is_empty() {
			return (None, false);
		}
		let mut output: Option<Frame> = None;
		let mut active_speakers = 0usize;
		let mut heard = false;
		let mut boosted = false;
		for speaker in &mut self.speakers {
			if !speaker.jitter_active && speaker.offset == speaker.length {
				speaker.activity = speaker.activity.saturating_sub(1);
				continue;
			}
			let mut gain: Option<f32> = None;
			let mut energy = 0.0;
			let mut filled = 0;
			let mut decoded = 0;
			while filled < 960 {
				if speaker.offset == speaker.length {
					// The shortest supported packet is 2.5ms: at most eight decodes per tick.
					if decoded == 8 {
						break;
					}
					let length = match speaker.jitter.pop_next() {
						PopResult::Empty => break,
						PopResult::Packet(opus) => {
							decoded += 1;
							let limit = speaker.pcm.len();
							let Ok(length) = speaker.decoder.decode_float(
								&opus,
								&mut speaker.pcm[..limit],
								false,
							) else {
								continue;
							};
							heard |= !opus.is_empty() && opus != davey::OPUS_SILENCE_PACKET;
							length
						}
						PopResult::Fec(next_opus) => {
							decoded += 1;
							// Preserve lost packet duration; recover lost frame N using Opus
							// in-band FEC embedded in queued packet N+1, falling back to PLC.
							let limit = speaker
								.decoder
								.get_last_packet_duration()
								.unwrap_or(960)
								.clamp(120, 5760) as usize;
							let Ok(length) = speaker
								.decoder
								.decode_float(next_opus, &mut speaker.pcm[..limit], true)
								.or_else(|_| {
									speaker.decoder.decode_float(
										&[],
										&mut speaker.pcm[..limit],
										false,
									)
								})
							else {
								continue;
							};
							length
						}
						PopResult::Missing => {
							decoded += 1;
							let limit = speaker
								.decoder
								.get_last_packet_duration()
								.unwrap_or(960)
								.clamp(120, 5760) as usize;
							let Ok(length) =
								speaker
									.decoder
									.decode_float(&[], &mut speaker.pcm[..limit], false)
							else {
								continue;
							};
							length
						}
					};
					speaker.offset = 0;
					speaker.length = length;
				}
				let speaker_gain = *gain.get_or_insert_with(|| {
					let g = f32::from(
						volumes
							.iter()
							.take(64)
							.find(|(user, _)| *user == speaker.user)
							.map_or(100, |(_, percent)| (*percent).min(MAX_USER_VOLUME_PERCENT)),
					) / 100.0;
					if g > 1.0 {
						boosted = true;
					}
					g
				});
				let out = output.get_or_insert([0.0; 960]);
				let count = (out.len() - filled).min(speaker.length - speaker.offset);
				for (mixed, sample) in out[filled..filled + count]
					.iter_mut()
					.zip(&speaker.pcm[speaker.offset..speaker.offset + count])
				{
					if sample.is_finite() {
						*mixed += sample * speaker_gain;
						energy += sample * sample;
					}
				}
				speaker.offset += count;
				filled += count;
			}
			if filled > 0 {
				active_speakers += 1;
				speaker.empty_streak = 0;
				let packet_samples = speaker
					.decoder
					.get_last_packet_duration()
					.unwrap_or(960)
					.clamp(120, 5760) as usize;
				speaker.jitter.trim_drift(packet_samples);
			} else {
				speaker.empty_streak = speaker.empty_streak.saturating_add(1);
				if speaker.empty_streak >= IDLE_EMPTY_STREAK {
					speaker.jitter_active = false;
				}
			}
			speaker.activity = crate::activity::hold(energy, speaker.activity);
		}
		let Some(mut output) = output else {
			return (None, heard);
		};
		if boosted || active_speakers > 1 {
			output
				.iter_mut()
				.for_each(|sample| *sample = soft_limit_sample(*sample));
		} else {
			output
				.iter_mut()
				.for_each(|sample| *sample = sample.clamp(-1.0, 1.0));
		}
		(Some(output), heard)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use opus2::{Application, Encoder};
	fn opus(frequency: f32) -> Vec<u8> {
		let mut encoder = Encoder::new(48_000, Channels::Mono, Application::Voip).unwrap();
		let pcm: Frame = std::array::from_fn(|i| (i as f32 * frequency).sin() * 0.2);
		let mut encoded = [0; 1275];
		let length = encoder.encode_float(&pcm, &mut encoded).unwrap();
		encoded[..length].to_vec()
	}
	#[test]
	fn independent_streams_mix_on_one_clock_and_release_on_leave() {
		let mut together = Mixer::default();
		let mut alice = Mixer::default();
		let mut bob = Mixer::default();
		for (user, ssrc, single, frequency) in [(1, 11, &mut alice, 0.03), (2, 22, &mut bob, 0.08)]
		{
			together.announce(user, ssrc).unwrap();
			single.announce(user, ssrc).unwrap();
			// Same sequence from separate SSRCs must never collide or share decoder state.
			let packet = opus(frequency);
			together.push(ssrc, 7, packet.clone());
			single.push(ssrc, 7, packet);
		}
		assert!(together.announce(3, 11).is_err());
		for _ in 0..2 {
			assert!(together.pop().0.is_none());
			assert!(alice.pop().0.is_none());
			assert!(bob.pop().0.is_none());
		}
		let mixed = together.pop().0.unwrap();
		let a = alice.pop().0.unwrap();
		let b = bob.pop().0.unwrap();
		assert!(a.iter().any(|s| s.abs() > 0.01));
		assert!(b.iter().any(|s| s.abs() > 0.01));
		for i in 0..960 {
			assert!((mixed[i] - (a[i] + b[i]).clamp(-1.0, 1.0)).abs() < 0.0001);
		}
		together.remove(1);
		assert_eq!(together.user(11), None);
		together.clear();
		assert!(together.pop().0.is_none());
		for user in 3..65 {
			together.announce(user, user as u32 + 100).unwrap();
		}
		assert!(together.announce(65, 165).is_err());
		assert_eq!(together.speakers.len(), 63);

		{
			let mut mixer = Mixer::default();
			mixer.announce(1, 11).unwrap();
			mixer.announce(2, 22).unwrap();
			for (volumes, expected) in [
				(vec![], 0.3),
				(vec![(1, 0)], 0.2),
				(vec![(1, 50), (2, 200)], 0.45),
				(vec![(1, 200), (2, 0)], 0.2),
				(vec![(1, 0), (2, 0)], 0.0),
				(vec![(99, 0)], 0.3),
				(vec![(1, u16::MAX)], 0.7),
			] {
				for speaker in &mut mixer.speakers {
					speaker.pcm.fill(speaker.user as f32 * 0.1);
					speaker.offset = 0;
					speaker.length = 960;
				}
				let frame = mixer.pop_with_volumes(&volumes).0.unwrap();
				assert!(
					frame
						.iter()
						.all(|sample| (*sample - expected).abs() < 0.0001)
				);
				assert_eq!(mixer.speaking().count(), 2);
			}
			for speaker in &mut mixer.speakers {
				speaker.pcm.fill(0.8);
				speaker.offset = 0;
			}
			assert!(
				mixer
					.pop_with_volumes(&[(1, 200)])
					.0
					.unwrap()
					.iter()
					.all(|s| *s == 1.0)
			);
		}
	}

	#[test]
	fn soft_limiter_bounds_boosted_samples_without_harsh_clipping() {
		// Unity and below-knee samples pass through transparently.
		for sample in [-0.9, -0.5, 0.0, 0.45, 0.9] {
			assert_eq!(soft_limit_sample(sample), sample);
		}
		// Non-finite samples sanitize safely to silence.
		for sample in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
			assert_eq!(soft_limit_sample(sample), 0.0);
		}
		// Above the 0.9 knee, saturation is smooth, monotonic, symmetric and stays inside [-1.0, 1.0].
		let a = soft_limit_sample(0.95);
		let b = soft_limit_sample(1.05);
		let c = soft_limit_sample(2.0);
		assert!(0.9 < a && a < b && b < c && c <= 1.0);
		assert!(
			b < 1.0,
			"moderate boost must saturate softly, not hard-clip"
		);
		assert!((soft_limit_sample(-1.05) + b).abs() < 1e-6);

		// End-to-end 500% boost through Mixer::pop_with_volumes smoothly bounds peaks.
		let mut mixer = Mixer::default();
		mixer.announce(1, 11).unwrap();
		for (i, sample) in mixer.speakers[0].pcm[..960].iter_mut().enumerate() {
			*sample = ((i as f32 * 0.05).sin()) * 0.35;
		}
		mixer.speakers[0].offset = 0;
		mixer.speakers[0].length = 960;
		let frame = mixer.pop_with_volumes(&[(1, 500)]).0.unwrap();
		assert!(
			frame
				.iter()
				.all(|sample| sample.is_finite() && (-1.0..=1.0).contains(sample))
		);
		// Peak input 0.35 * 5.0 = 1.75 should engage the soft knee above 0.9 without exceeding 1.0.
		let peak = frame.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
		assert!(peak > 0.95 && peak <= 1.0, "peak={peak}");
	}
	#[test]
	fn short_packets_fill_realtime_ticks_without_silence_or_reorder_starvation() {
		for samples in [120, 240, 480, 960, 2880] {
			let mut mixer = Mixer::default();
			mixer.announce(1, 11).unwrap();
			let mut encoder = Encoder::new(48_000, Channels::Mono, Application::Audio).unwrap();
			let mut reference = Decoder::new(48_000, Channels::Mono).unwrap();
			let mut expected = std::collections::VecDeque::new();
			let mut sequence = 0;
			let mut played = 0;
			for tick in 0..18 {
				// Packets arrive at their actual duration, before the shared 20ms playout tick.
				let packets = if samples <= 960 {
					960 / samples
				} else {
					usize::from(tick % 3 == 0)
				};
				for _ in 0..packets {
					let pcm: Vec<_> = (0..samples)
						.map(|index| {
							((usize::from(sequence) * samples + index) as f32 * 0.037).sin() * 0.2
						})
						.collect();
					let mut encoded = [0; 1275];
					let len = encoder.encode_float(&pcm, &mut encoded).unwrap();
					let packet = &encoded[..len];
					let mut decoded = [0.0; 5760];
					let length = reference.decode_float(packet, &mut decoded, false).unwrap();
					assert_eq!(length, samples);
					expected.extend(decoded[..length].iter().copied());
					mixer.push(11, sequence, packet.to_vec());
					sequence = sequence.wrapping_add(1);
				}
				if let Some(frame) = mixer.pop().0 {
					played += 1;
					for actual in frame {
						let expected = expected
							.pop_front()
							.expect("playout cannot outrun received PCM");
						assert!(
							(actual - expected).abs() < 0.0001,
							"duration={samples} tick={tick}"
						);
					}
				}
			}
			assert!(
				played >= 16,
				"duration={samples}: short packets must not starve"
			);
		}
	}

	#[test]
	fn packet_loss_preserves_short_and_long_packet_timing() {
		for samples in [240, 2880, 5760] {
			let mut mixer = Mixer::default();
			mixer.announce(1, 11).unwrap();
			let mut encoder = Encoder::new(48_000, Channels::Mono, Application::Audio).unwrap();
			encoder.set_bitrate(opus2::Bitrate::Bits(32_000)).unwrap();
			let mut reference = Decoder::new(48_000, Channels::Mono).unwrap();
			let mut expected = Vec::new();
			for sequence in 0..4 {
				let mut encoded = [0; 1275];
				let input: Vec<f32> = (0..samples.min(2880))
					.map(|i| (i as f32 * 0.037).sin() * 0.2)
					.collect();
				let mut len = encoder.encode_float(&input, &mut encoded).unwrap();
				if samples == 5760 {
					// A valid 120ms Opus packet can aggregate two matching 60ms packets.
					let packet = encoded[..len].to_vec();
					len = opus2::Repacketizer::new()
						.unwrap()
						.combine(&[&packet, &packet], &mut encoded)
						.unwrap();
				}
				let mut decoded = vec![0.0; samples];
				let packet = if sequence == 1 {
					&[][..]
				} else {
					&encoded[..len]
				};
				assert_eq!(
					reference.decode_float(packet, &mut decoded, false).unwrap(),
					samples
				);
				expected.extend(decoded);
				if sequence != 1 {
					mixer.push(11, sequence, packet.to_vec());
				}
			}
			assert!(mixer.pop().0.is_none());
			assert!(mixer.pop().0.is_none());
			for expected in expected.as_chunks::<960>().0 {
				let frame = mixer.pop().0.expect("one 20ms frame per playout tick");
				for (actual, expected) in frame.iter().zip(expected) {
					assert!(
						(actual - expected).abs() < 0.0001,
						"packet duration={samples}"
					);
				}
			}
		}
	}

	#[test]
	fn single_packet_loss_uses_opus_inband_fec_when_next_packet_is_queued() {
		let mut mixer = Mixer::default();
		mixer.announce(1, 11).unwrap();
		let mut encoder = Encoder::new(48_000, Channels::Mono, Application::Voip).unwrap();
		encoder.set_bitrate(opus2::Bitrate::Bits(32_000)).unwrap();
		encoder.set_inband_fec(true).unwrap();
		encoder.set_packet_loss_perc(20).unwrap();

		let mut packets = Vec::new();
		for seq in 0..8usize {
			let pcm: Frame = std::array::from_fn(|i| {
				let t = (seq * 960 + i) as f32;
				(t * 0.045).sin() * 0.25 + (t * 0.091).sin() * 0.1
			});
			let mut encoded = [0u8; 1275];
			let len = encoder.encode_float(&pcm, &mut encoded).unwrap();
			packets.push(encoded[..len].to_vec());
		}

		// Reference decoder applies FEC using packet 6 when packet 5 is lost.
		let mut ref_fec = Decoder::new(48_000, Channels::Mono).unwrap();
		let mut expected_frames = Vec::new();
		for seq in 0..8usize {
			let mut decoded = [0.0f32; 960];
			let len = if seq == 5 {
				ref_fec
					.decode_float(&packets[6], &mut decoded, true)
					.unwrap()
			} else {
				ref_fec
					.decode_float(&packets[seq], &mut decoded, false)
					.unwrap()
			};
			assert_eq!(len, 960);
			expected_frames.push(decoded);
		}

		// Push all packets except sequence 5 so packet 6 is already queued when 5 is popped.
		for (seq, packet) in packets.into_iter().enumerate() {
			if seq != 5 {
				mixer.push(11, seq as u16, packet);
			}
		}
		assert!(mixer.pop().0.is_none());
		assert!(mixer.pop().0.is_none());
		for (seq, expected) in expected_frames.iter().enumerate() {
			let actual = mixer.pop().0.expect("frame must play smoothly across FEC");
			for (a, e) in actual.iter().zip(expected) {
				assert!(
					(a - e).abs() < 0.0001,
					"FEC mismatch at seq={seq}: actual={a}, expected={e}"
				);
			}
		}
	}

	#[test]
	fn idle_speakers_fast_path_without_stranding_new_packets() {
		let mut mixer = Mixer::default();
		assert_eq!(mixer.pop(), (None, false));

		for user in 1..=8u64 {
			mixer.announce(user, user as u32 + 10).unwrap();
		}
		// Announced speakers start idle and fast-path immediately to `(None, false)`.
		for _ in 0..20 {
			assert_eq!(mixer.pop_with_volumes(&[(1, 300)]), (None, false));
		}
		assert!(mixer.speakers.iter().all(|s| !s.jitter_active));

		// Pushing a packet wakes that speaker immediately through normal jitter priming.
		mixer.push(11, 1, opus(0.05));
		assert!(mixer.speakers[0].jitter_active);
		assert!(mixer.pop().0.is_none());
		assert!(mixer.pop().0.is_none());
		let (frame, heard) = mixer.pop();
		assert!(frame.is_some() && heard);

		// After PLC + idle ticks, speaker returns to idle fast-path and activity decays to 0.
		for _ in 0..20 {
			let _ = mixer.pop();
		}
		assert!(!mixer.speakers[0].jitter_active);
		assert_eq!(mixer.speaking().count(), 0);
	}
}
