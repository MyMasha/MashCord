//! Safe-Rust microphone voice message recorder producing RFC 3533 / RFC 7845 Ogg/Opus bytes
//! and a bounded <= 256-sample base64 RMS waveform preview.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use opus2::{Application, Bitrate, Channels, Encoder};
use std::sync::{
	Arc, Mutex,
	atomic::{AtomicBool, AtomicU32, Ordering},
};

/// Output sample rate required by RFC 7845 Ogg/Opus.
pub const SAMPLE_RATE: u32 = 48_000;
/// 20 ms frame size at 48 kHz mono.
pub const FRAME_SAMPLES: usize = 960;
/// Maximum voice message duration (20 minutes).
pub const MAX_DURATION_SECS: f64 = 1200.0;
/// Maximum output Ogg/Opus buffer size (20 MiB).
pub const MAX_OGG_BYTES: usize = 20 * 1024 * 1024;
/// Maximum number of waveform amplitude samples stored in Discord metadata.
pub const MAX_WAVEFORM_SAMPLES: usize = 256;
/// Pre-skip reported in `OpusHead` (312 samples = 6.5 ms at 48 kHz).
const OPUS_PRE_SKIP: u16 = 312;
const OPUS_BITRATE_BPS: i32 = 32_000;
const OGG_SERIAL: u32 = 0x4D41_5348; // "MASH"

/// Finished voice message ready for `discord_api::upload::Source::voice_message`.
#[derive(Clone, Debug)]
pub struct RecordedVoiceMessage {
	pub ogg_bytes: Vec<u8>,
	pub duration_secs: f64,
	pub waveform_b64: String,
}

/// Live progress snapshot returned by [`VoiceRecorder::poll`].
#[derive(Clone, Debug, Default)]
pub struct RecorderSnapshot {
	pub elapsed_secs: f64,
	pub live_level: f32,
	pub waveform_preview: Vec<u8>,
	pub capped: bool,
}

struct SharedState {
	pcm_queue: rtrb::Producer<f32>,
	capped: Arc<AtomicBool>,
	live_level_bits: Arc<AtomicU32>,
}

struct RecorderStats {
	samples_48k: u64,
	capped: bool,
	preview_buckets: Vec<u8>,
	raw_rms: Vec<f32>,
}

/// Active microphone recording session.
pub struct VoiceRecorder {
	stream: Option<cpal::Stream>,
	stop: Arc<AtomicBool>,
	capped: Arc<AtomicBool>,
	live_level_bits: Arc<AtomicU32>,
	stats: Arc<Mutex<RecorderStats>>,
	worker: Option<std::thread::JoinHandle<Result<RecordedVoiceMessage, &'static str>>>,
}

impl VoiceRecorder {
	/// Begins capturing from `input_device_name` (or the default input device when `None`).
	pub fn start(input_device_name: Option<&str>) -> Result<Self, &'static str> {
		let host = cpal::default_host();
		let device = if let Some(wanted) = input_device_name.filter(|s| !s.trim().is_empty()) {
			host.input_devices()
				.ok()
				.and_then(|mut devs| {
					devs.find(|d| d.description().is_ok_and(|desc| desc.name() == wanted))
				})
				.or_else(|| host.default_input_device())
		} else {
			host.default_input_device()
		}
		.ok_or("No microphone input device available")?;

		let supported = device
			.default_input_config()
			.map_err(|_| "Could not query microphone configuration")?;
		let sample_format = supported.sample_format();
		let config: cpal::StreamConfig = supported.into();
		let in_rate = config.sample_rate;
		let in_channels = usize::from(config.channels).max(1);

		let (producer, consumer) = rtrb::RingBuffer::<f32>::new(SAMPLE_RATE as usize * 2);
		let stop = Arc::new(AtomicBool::new(false));
		let capped = Arc::new(AtomicBool::new(false));
		let live_level_bits = Arc::new(AtomicU32::new(0));
		let stats = Arc::new(Mutex::new(RecorderStats {
			samples_48k: 0,
			capped: false,
			preview_buckets: Vec::with_capacity(MAX_WAVEFORM_SAMPLES),
			raw_rms: Vec::with_capacity(1024),
		}));

		let shared = Arc::new(Mutex::new(SharedState {
			pcm_queue: producer,
			capped: capped.clone(),
			live_level_bits: live_level_bits.clone(),
		}));

		let stream = match sample_format {
			cpal::SampleFormat::F32 => {
				build_input_stream::<f32>(&device, &config, in_channels, shared)
			}
			cpal::SampleFormat::I16 => {
				build_input_stream::<i16>(&device, &config, in_channels, shared)
			}
			cpal::SampleFormat::U16 => {
				build_input_stream::<u16>(&device, &config, in_channels, shared)
			}
			_ => return Err("Unsupported microphone sample format"),
		}?;
		stream
			.play()
			.map_err(|_| "Could not start microphone capture")?;

		let worker_stop = stop.clone();
		let worker_capped = capped.clone();
		let worker_stats = stats.clone();
		let worker = std::thread::Builder::new()
			.name("mashcord-voice-recorder".into())
			.spawn(move || encode_loop(consumer, in_rate, worker_stop, worker_capped, worker_stats))
			.map_err(|_| "Could not start voice recorder thread")?;

		Ok(Self {
			stream: Some(stream),
			stop,
			capped,
			live_level_bits,
			stats,
			worker: Some(worker),
		})
	}

	/// Returns the current elapsed recording time, live level (`0.0..=1.0`), and waveform preview.
	pub fn poll(&self) -> RecorderSnapshot {
		let live_level = f32::from_bits(self.live_level_bits.load(Ordering::Relaxed));
		let capped = self.capped.load(Ordering::Relaxed);
		let Ok(guard) = self.stats.lock() else {
			return RecorderSnapshot {
				live_level,
				capped,
				..Default::default()
			};
		};
		RecorderSnapshot {
			elapsed_secs: guard.samples_48k as f64 / f64::from(SAMPLE_RATE),
			live_level,
			waveform_preview: guard.preview_buckets.clone(),
			capped: capped || guard.capped,
		}
	}

	/// Aborts recording and discards captured audio.
	pub fn cancel(mut self) {
		self.stop.store(true, Ordering::Release);
		drop(self.stream.take());
		if let Some(worker) = self.worker.take() {
			let _ = worker.join();
		}
	}

	/// Stops capturing, finalizes the Ogg/Opus stream with EOS, and returns the payload.
	pub fn finish(mut self) -> Result<RecordedVoiceMessage, &'static str> {
		self.stop.store(true, Ordering::Release);
		drop(self.stream.take());
		let worker = self.worker.take().ok_or("Recorder already stopped")?;
		worker.join().map_err(|_| "Voice recorder thread failed")?
	}
}

impl Drop for VoiceRecorder {
	fn drop(&mut self) {
		self.stop.store(true, Ordering::Release);
		drop(self.stream.take());
	}
}

fn build_input_stream<T>(
	device: &cpal::Device,
	config: &cpal::StreamConfig,
	channels: usize,
	shared: Arc<Mutex<SharedState>>,
) -> Result<cpal::Stream, &'static str>
where
	T: cpal::SizedSample,
	f32: cpal::FromSample<T>,
{
	device
		.build_input_stream(
			*config,
			move |data: &[T], _| {
				let Ok(mut state) = shared.try_lock() else {
					return;
				};
				if state.capped.load(Ordering::Relaxed) {
					return;
				}
				let mut peak = 0.0f32;
				for frame in data.chunks(channels) {
					let mut sum = 0.0f32;
					for sample in frame {
						sum += sample.to_sample::<f32>();
					}
					let mono = (sum / frame.len() as f32).clamp(-1.0, 1.0);
					peak = peak.max(mono.abs());
					let _ = state.pcm_queue.push(mono);
				}
				state
					.live_level_bits
					.store(peak.to_bits(), Ordering::Relaxed);
			},
			|_err| {},
			None,
		)
		.map_err(|_| "Could not open microphone stream")
}

/// Safe linear resampler from `in_rate` mono to 48 kHz mono.
pub struct LinearResampler {
	ratio: f64,
	pos: f64,
	last: f32,
}

impl LinearResampler {
	pub fn new(in_rate: u32) -> Self {
		let rate = in_rate.max(8_000);
		Self {
			ratio: f64::from(rate) / f64::from(SAMPLE_RATE),
			pos: 0.0,
			last: 0.0,
		}
	}

	pub fn push(&mut self, input: &[f32], output: &mut Vec<f32>) {
		if input.is_empty() {
			return;
		}
		if (self.ratio - 1.0).abs() < f64::EPSILON {
			output.extend_from_slice(input);
			self.last = *input.last().unwrap_or(&0.0);
			return;
		}
		while self.pos < input.len() as f64 {
			let idx = self.pos.floor() as isize;
			let frac = (self.pos - idx as f64) as f32;
			let s0 = if idx < 0 {
				self.last
			} else {
				input[idx as usize]
			};
			let s1 = input.get((idx + 1).max(0) as usize).copied().unwrap_or(s0);
			output.push(s0 + (s1 - s0) * frac);
			self.pos += self.ratio;
		}
		self.pos -= input.len() as f64;
		self.last = *input.last().unwrap_or(&0.0);
	}
}

fn encode_loop(
	mut consumer: rtrb::Consumer<f32>,
	in_rate: u32,
	stop: Arc<AtomicBool>,
	capped: Arc<AtomicBool>,
	stats: Arc<Mutex<RecorderStats>>,
) -> Result<RecordedVoiceMessage, &'static str> {
	let mut encoder = Encoder::new(SAMPLE_RATE, Channels::Mono, Application::Voip)
		.map_err(|_| "Could not initialize Opus encoder")?;
	let _ = encoder.set_bitrate(Bitrate::Bits(OPUS_BITRATE_BPS));
	let _ = encoder.set_signal(opus2::Signal::Voice);

	let mut muxer = OggOpusMuxer::new(OGG_SERIAL, SAMPLE_RATE, OPUS_PRE_SKIP);
	let mut resampler = LinearResampler::new(in_rate);
	let mut raw_in = Vec::with_capacity(4096);
	let mut fifo_48k = Vec::with_capacity(FRAME_SAMPLES * 4);
	let mut packet = vec![0u8; 4000];
	let mut total_samples: u64 = 0;
	let max_samples = (MAX_DURATION_SECS * f64::from(SAMPLE_RATE)) as u64;

	loop {
		raw_in.clear();
		let avail = consumer.slots();
		if avail > 0
			&& let Ok(chunk) = consumer.read_chunk(avail.min(4096))
		{
			let (first, second) = chunk.as_slices();
			raw_in.extend_from_slice(first);
			raw_in.extend_from_slice(second);
			chunk.commit_all();
		}
		if !raw_in.is_empty() {
			resampler.push(&raw_in, &mut fifo_48k);
		}
		while fifo_48k.len() >= FRAME_SAMPLES {
			if total_samples >= max_samples || muxer.bytes().len() >= MAX_OGG_BYTES - 4096 {
				capped.store(true, Ordering::Release);
				if let Ok(mut guard) = stats.lock() {
					guard.capped = true;
				}
				break;
			}
			let frame: Vec<f32> = fifo_48k.drain(..FRAME_SAMPLES).collect();
			let rms = frame_rms(&frame);
			let encoded_len = encoder
				.encode_float(&frame, &mut packet)
				.map_err(|_| "Opus encoding failed")?;
			total_samples = total_samples.saturating_add(FRAME_SAMPLES as u64);
			muxer.push_packet(&packet[..encoded_len], FRAME_SAMPLES as u64)?;
			if let Ok(mut guard) = stats.lock() {
				guard.samples_48k = total_samples;
				guard.raw_rms.push(rms);
				guard.preview_buckets = downsample_waveform(&guard.raw_rms, MAX_WAVEFORM_SAMPLES);
			}
		}
		if capped.load(Ordering::Relaxed) {
			break;
		}
		if stop.load(Ordering::Acquire) && consumer.slots() == 0 {
			break;
		}
		if raw_in.is_empty() {
			std::thread::sleep(std::time::Duration::from_millis(5));
		}
	}

	// Flush a final partial frame padded with silence if non-empty.
	if !fifo_48k.is_empty()
		&& total_samples < max_samples
		&& muxer.bytes().len() < MAX_OGG_BYTES - 4096
	{
		fifo_48k.resize(FRAME_SAMPLES, 0.0);
		let rms = frame_rms(&fifo_48k);
		if let Ok(encoded_len) = encoder.encode_float(&fifo_48k, &mut packet) {
			total_samples = total_samples.saturating_add(FRAME_SAMPLES as u64);
			let _ = muxer.push_packet(&packet[..encoded_len], FRAME_SAMPLES as u64);
			if let Ok(mut guard) = stats.lock() {
				guard.samples_48k = total_samples;
				guard.raw_rms.push(rms);
			}
		}
	}

	if total_samples == 0 {
		return Err("Recording is empty");
	}
	let ogg_bytes = muxer.finish();
	let duration_secs =
		(total_samples as f64 / f64::from(SAMPLE_RATE)).clamp(0.05, MAX_DURATION_SECS);
	let waveform = stats
		.lock()
		.map(|g| downsample_waveform(&g.raw_rms, MAX_WAVEFORM_SAMPLES))
		.unwrap_or_else(|_| vec![0]);
	let waveform_b64 = encode_base64(&waveform);
	Ok(RecordedVoiceMessage {
		ogg_bytes,
		duration_secs,
		waveform_b64,
	})
}

fn frame_rms(samples: &[f32]) -> f32 {
	if samples.is_empty() {
		return 0.0;
	}
	let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
	(sum_sq / samples.len() as f32).sqrt().clamp(0.0, 1.0)
}

/// Downsamples arbitrary RMS frame readings into at most `max_buckets` `u8` amplitude bars.
pub fn downsample_waveform(rms: &[f32], max_buckets: usize) -> Vec<u8> {
	if rms.is_empty() || max_buckets == 0 {
		return vec![0];
	}
	let count = rms.len().min(max_buckets);
	let mut out = Vec::with_capacity(count);
	for i in 0..count {
		let start = i * rms.len() / count;
		let end = ((i + 1) * rms.len() / count).max(start + 1).min(rms.len());
		let peak = rms[start..end].iter().copied().fold(0.0f32, f32::max);
		// Slight perceptual curve so normal speech stays readable in the waveform bar.
		let scaled = (peak.sqrt() * 255.0).round().clamp(0.0, 255.0) as u8;
		out.push(scaled);
	}
	out
}

/// Standard base64 encoder (RFC 4648) with `=` padding.
pub fn encode_base64(input: &[u8]) -> String {
	const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
	let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
	for chunk in input.chunks(3) {
		let b0 = u32::from(chunk[0]);
		let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
		let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
		let n = (b0 << 16) | (b1 << 8) | b2;
		out.push(TABLE[((n >> 18) & 63) as usize] as char);
		out.push(TABLE[((n >> 12) & 63) as usize] as char);
		out.push(if chunk.len() > 1 {
			TABLE[((n >> 6) & 63) as usize] as char
		} else {
			'='
		});
		out.push(if chunk.len() > 2 {
			TABLE[(n & 63) as usize] as char
		} else {
			'='
		});
	}
	out
}

/// RFC 3533 Ogg CRC-32 (polynomial `0x04c11db7`, non-reflected, init `0`, xorout `0`).
pub fn ogg_crc32(data: &[u8]) -> u32 {
	let mut crc: u32 = 0;
	for &byte in data {
		crc ^= u32::from(byte) << 24;
		for _ in 0..8 {
			if crc & 0x8000_0000 != 0 {
				crc = (crc << 1) ^ 0x04c1_1db7;
			} else {
				crc <<= 1;
			}
		}
	}
	crc
}

/// Safe-Rust RFC 3533 / RFC 7845 Ogg/Opus muxer.
pub struct OggOpusMuxer {
	serial: u32,
	sequence: u32,
	granule: u64,
	out: Vec<u8>,
	pending_packets: Vec<Vec<u8>>,
	pending_granule: u64,
}

impl OggOpusMuxer {
	/// Creates a new muxer pre-populated with `OpusHead` (BOS) and `OpusTags` pages.
	pub fn new(serial: u32, input_sample_rate: u32, pre_skip: u16) -> Self {
		let mut muxer = Self {
			serial,
			sequence: 0,
			granule: 0,
			out: Vec::with_capacity(4096),
			pending_packets: Vec::new(),
			pending_granule: 0,
		};
		// RFC 7845 OpusHead (19 bytes for mapping family 0).
		let mut head = Vec::with_capacity(19);
		head.extend_from_slice(b"OpusHead");
		head.push(1); // version
		head.push(1); // channel count (mono)
		head.extend_from_slice(&pre_skip.to_le_bytes());
		head.extend_from_slice(&input_sample_rate.to_le_bytes());
		head.extend_from_slice(&0i16.to_le_bytes()); // output gain
		head.push(0); // channel mapping family 0
		muxer.write_page(0x02, 0, &[head]);

		// RFC 7845 OpusTags.
		let vendor = b"MashCord";
		let mut tags = Vec::with_capacity(8 + 4 + vendor.len() + 4);
		tags.extend_from_slice(b"OpusTags");
		tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
		tags.extend_from_slice(vendor);
		tags.extend_from_slice(&0u32.to_le_bytes()); // 0 user comments
		muxer.write_page(0x00, 0, &[tags]);
		muxer
	}

	pub fn bytes(&self) -> &[u8] {
		&self.out
	}

	/// Appends one Opus packet covering `granule_delta` samples at 48 kHz.
	pub fn push_packet(&mut self, packet: &[u8], granule_delta: u64) -> Result<(), &'static str> {
		if packet.is_empty() {
			return Ok(());
		}
		if self.out.len().saturating_add(packet.len() + 256) > MAX_OGG_BYTES {
			return Err("Voice message exceeds 20 MiB limit");
		}
		self.granule = self.granule.saturating_add(granule_delta);
		self.pending_granule = self.granule;
		self.pending_packets.push(packet.to_vec());
		// Flush every 50 packets (~1 second) or if payload exceeds ~4 KiB.
		let queued_bytes: usize = self.pending_packets.iter().map(Vec::len).sum();
		if self.pending_packets.len() >= 50 || queued_bytes >= 4096 {
			self.flush_data_page(false);
		}
		Ok(())
	}

	/// Flushes any buffered packets with the EOS (`0x04`) flag and returns the final Ogg bytes.
	pub fn finish(mut self) -> Vec<u8> {
		self.flush_data_page(true);
		self.out
	}

	fn flush_data_page(&mut self, eos: bool) {
		let packets = std::mem::take(&mut self.pending_packets);
		let flag = if eos { 0x04 } else { 0x00 };
		if packets.is_empty() {
			if eos {
				self.write_page(flag, self.pending_granule, &[]);
			}
			return;
		}
		self.write_page(flag, self.pending_granule, &packets);
	}

	fn write_page(&mut self, header_type: u8, granule: u64, packets: &[Vec<u8>]) {
		let mut lacing = Vec::new();
		let mut payload = Vec::new();
		for packet in packets {
			let mut rem = packet.len();
			while rem >= 255 {
				lacing.push(255u8);
				rem -= 255;
			}
			lacing.push(rem as u8);
			payload.extend_from_slice(packet);
		}
		// Ensure Ogg page segment count fits in u8 (max 255 segments).
		if lacing.len() > 255 && packets.len() > 1 {
			let mid = packets.len() / 2;
			self.write_page(header_type & !0x04, granule, &packets[..mid]);
			self.write_page(header_type, granule, &packets[mid..]);
			return;
		}
		let start = self.out.len();
		self.out.extend_from_slice(b"OggS");
		self.out.push(0); // stream structure version
		self.out.push(header_type);
		self.out.extend_from_slice(&granule.to_le_bytes());
		self.out.extend_from_slice(&self.serial.to_le_bytes());
		self.out.extend_from_slice(&self.sequence.to_le_bytes());
		self.sequence = self.sequence.wrapping_add(1);
		let crc_offset = self.out.len();
		self.out.extend_from_slice(&0u32.to_le_bytes());
		self.out.push(lacing.len() as u8);
		self.out.extend_from_slice(&lacing);
		self.out.extend_from_slice(&payload);
		let crc = ogg_crc32(&self.out[start..]);
		self.out[crc_offset..crc_offset + 4].copy_from_slice(&crc.to_le_bytes());
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn parse_ogg_pages(bytes: &[u8]) -> Vec<(u8, u64, u32, Vec<u8>)> {
		let mut pages = Vec::new();
		let mut pos = 0;
		while pos < bytes.len() {
			assert_eq!(&bytes[pos..pos + 4], b"OggS");
			assert_eq!(bytes[pos + 4], 0);
			let header_type = bytes[pos + 5];
			let granule = u64::from_le_bytes(bytes[pos + 6..pos + 14].try_into().unwrap());
			let seq = u32::from_le_bytes(bytes[pos + 18..pos + 22].try_into().unwrap());
			let stored_crc = u32::from_le_bytes(bytes[pos + 22..pos + 26].try_into().unwrap());
			let seg_count = usize::from(bytes[pos + 26]);
			let header_end = pos + 27 + seg_count;
			let body_len: usize = bytes[pos + 27..header_end]
				.iter()
				.map(|&b| usize::from(b))
				.sum();
			let page_end = header_end + body_len;
			let mut copy = bytes[pos..page_end].to_vec();
			copy[22..26].fill(0);
			assert_eq!(ogg_crc32(&copy), stored_crc, "CRC mismatch on page {seq}");
			pages.push((
				header_type,
				granule,
				seq,
				bytes[header_end..page_end].to_vec(),
			));
			pos = page_end;
		}
		pages
	}

	#[test]
	fn ogg_opus_muxer_writes_valid_bos_tags_data_eos_and_crc() {
		let mut muxer = OggOpusMuxer::new(0x1122_3344, 48_000, OPUS_PRE_SKIP);
		muxer.push_packet(&[0xF8, 0xFF, 0xFE], 960).unwrap();
		muxer.push_packet(&vec![0xAB; 300], 960).unwrap();
		let bytes = muxer.finish();
		let pages = parse_ogg_pages(&bytes);
		assert_eq!(pages.len(), 3);
		// BOS OpusHead page.
		assert_eq!(pages[0].0, 0x02);
		assert_eq!(pages[0].1, 0);
		assert_eq!(pages[0].2, 0);
		assert_eq!(&pages[0].3[..8], b"OpusHead");
		assert_eq!(pages[0].3[8], 1);
		assert_eq!(pages[0].3[9], 1);
		// OpusTags page.
		assert_eq!(pages[1].0, 0x00);
		assert_eq!(pages[1].2, 1);
		assert_eq!(&pages[1].3[..8], b"OpusTags");
		// Final EOS data page.
		assert_eq!(pages[2].0, 0x04);
		assert_eq!(pages[2].1, 1920);
		assert_eq!(pages[2].2, 2);
		assert_eq!(pages[2].3.len(), 303);
	}

	#[test]
	fn waveform_downsampling_and_base64_are_bounded() {
		let rms: Vec<f32> = (0..1000).map(|i| (i as f32) / 1000.0).collect();
		let wave = downsample_waveform(&rms, MAX_WAVEFORM_SAMPLES);
		assert_eq!(wave.len(), MAX_WAVEFORM_SAMPLES);
		assert!(wave[0] < wave[wave.len() - 1]);
		let encoded = encode_base64(&wave);
		assert!(encoded.len() <= 344);
		assert_eq!(encode_base64(b"foo"), "Zm9v");
		assert_eq!(encode_base64(b"fo"), "Zm8=");
	}

	#[test]
	fn linear_resampler_converts_44100_to_48000() {
		let mut resampler = LinearResampler::new(44_100);
		let input = vec![0.25f32; 4410];
		let mut out = Vec::new();
		resampler.push(&input, &mut out);
		assert!((out.len() as isize - 4800).abs() <= 2);
		assert!(out.iter().all(|s| (*s - 0.25).abs() < 0.001));
	}
}
