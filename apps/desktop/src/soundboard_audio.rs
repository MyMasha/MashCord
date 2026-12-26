//! Non-blocking Discord CDN soundboard audio fetcher & cpal player (<= 1 MiB, 0..=200% gain).
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use model::{Id, stage_events::MAX_SOUNDBOARD_CDN_BYTES};
use std::{
	collections::VecDeque,
	io::Cursor,
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
	time::{Duration, Instant},
};

const MAX_CACHE_ENTRIES: usize = 8;
const MAX_DURATION_SECS: usize = 10;

/// Returns the fixed Discord CDN URL for a soundboard sound ID.
pub fn cdn_url(sound_id: Id) -> Option<String> {
	(sound_id.0 != 0).then(|| format!("https://cdn.discordapp.com/soundboard-sounds/{sound_id}"))
}

type CacheEntry = (Id, Arc<[u8]>);

#[derive(Clone, Default)]
struct Cache {
	entries: Arc<Mutex<VecDeque<CacheEntry>>>,
}

impl Cache {
	fn get(&self, id: Id) -> Option<Arc<[u8]>> {
		let guard = self.entries.lock().ok()?;
		guard.iter().find(|(k, _)| *k == id).map(|(_, v)| v.clone())
	}

	fn put(&self, id: Id, bytes: Arc<[u8]>) {
		if bytes.len() > MAX_SOUNDBOARD_CDN_BYTES {
			return;
		}
		if let Ok(mut guard) = self.entries.lock() {
			guard.retain(|(k, _)| *k != id);
			while guard.len() >= MAX_CACHE_ENTRIES {
				guard.pop_front();
			}
			guard.push_back((id, bytes));
		}
	}
}

struct Request {
	generation: u64,
	sound_id: Id,
	/// Combined volume percent (`0..=200`), already scaled by sound & user soundboard volume.
	volume_percent: u8,
}

struct Slot {
	pending: Mutex<Option<Request>>,
	wake: std::sync::Condvar,
	closed: AtomicBool,
}

impl Slot {
	fn new() -> Self {
		Self {
			pending: Mutex::new(None),
			wake: std::sync::Condvar::new(),
			closed: AtomicBool::new(false),
		}
	}

	fn push(&self, req: Request) {
		if let Ok(mut pending) = self.pending.lock() {
			*pending = Some(req);
			self.wake.notify_one();
		}
	}

	fn wake(&self) {
		self.wake.notify_one();
	}

	fn close(&self) {
		if let Ok(mut pending) = self.pending.lock() {
			*pending = None;
			self.closed.store(true, Ordering::Release);
			self.wake.notify_one();
		}
	}

	fn take_blocking(&self) -> Option<Request> {
		let mut pending = self.pending.lock().ok()?;
		loop {
			if let Some(item) = pending.take() {
				return Some(item);
			}
			if self.closed.load(Ordering::Acquire) {
				return None;
			}
			pending = self.wake.wait(pending).ok()?;
		}
	}

	fn wait_until_changed(&self, generation: &AtomicU64, req_gen: u64, timeout: Duration) {
		if let Ok(pending) = self.pending.lock()
			&& generation.load(Ordering::Acquire) == req_gen
			&& !self.closed.load(Ordering::Acquire)
		{
			let _ = self.wake.wait_timeout(pending, timeout);
		}
	}
}

/// Computes effective playback percent (`0..=200`) from a sound's `0.0..=1.0` gain
/// and the user's `soundboard_volume` preference (`0..=200`).
pub fn effective_volume_percent(sound_volume: f64, user_volume: u8) -> u8 {
	let sv = if sound_volume.is_finite() {
		sound_volume.clamp(0.0, 1.0)
	} else {
		1.0
	};
	let uv = f64::from(user_volume.min(200));
	(sv * uv).round().clamp(0.0, 200.0) as u8
}

/// Lazy, non-blocking soundboard CDN audio player.
#[derive(Default)]
pub struct SoundboardPlayer {
	slot: Option<Arc<Slot>>,
	generation: Arc<AtomicU64>,
	cache: Cache,
}

impl SoundboardPlayer {
	pub fn stop(&mut self) {
		self.generation.fetch_add(1, Ordering::AcqRel);
		if let Some(slot) = &self.slot {
			slot.wake();
		}
	}

	/// Plays a Discord CDN soundboard sound scaled by `sound_volume` (`0.0..=1.0`)
	/// and `user_volume` (`0..=200`). Returns silently if volume is 0 or audio is unavailable.
	pub fn play(&mut self, sound_id: Id, sound_volume: f64, user_volume: u8) {
		let volume_percent = effective_volume_percent(sound_volume, user_volume);
		if sound_id.0 == 0 || volume_percent == 0 {
			return;
		}
		if self.slot.is_none() {
			let slot = Arc::new(Slot::new());
			let worker_slot = slot.clone();
			let generation = self.generation.clone();
			let cache = self.cache.clone();
			if std::thread::Builder::new()
				.name("mashcord-soundboard-audio".into())
				.spawn(move || worker_loop(worker_slot, generation, cache))
				.is_err()
			{
				return;
			}
			self.slot = Some(slot);
		}
		let req_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
		self.slot.as_ref().expect("worker started").push(Request {
			generation: req_gen,
			sound_id,
			volume_percent,
		});
	}
}

impl Drop for SoundboardPlayer {
	fn drop(&mut self) {
		self.stop();
		if let Some(slot) = &self.slot {
			slot.close();
		}
	}
}

fn worker_loop(slot: Arc<Slot>, generation: Arc<AtomicU64>, cache: Cache) {
	let Ok(rt) = tokio::runtime::Builder::new_current_thread()
		.enable_all()
		.build()
	else {
		return;
	};
	let Ok(client) = wreq::Client::builder()
		.emulation(client_core::fingerprint::emulation())
		.user_agent(client_core::fingerprint::user_agent())
		.https_only(true)
		.no_proxy()
		.redirect(wreq::redirect::Policy::none())
		.retry(wreq::retry::Policy::never())
		.timeout(Duration::from_secs(10))
		.connect_timeout(Duration::from_secs(5))
		.build()
	else {
		return;
	};
	while let Some(req) = slot.take_blocking() {
		if generation.load(Ordering::Acquire) != req.generation {
			continue;
		}
		let bytes = if let Some(cached) = cache.get(req.sound_id) {
			cached
		} else {
			let Some(url) = cdn_url(req.sound_id) else {
				continue;
			};
			let Ok(downloaded) = rt.block_on(fetch_bounded(&client, &url)) else {
				continue;
			};
			let arc: Arc<[u8]> = Arc::from(downloaded);
			cache.put(req.sound_id, arc.clone());
			arc
		};
		if generation.load(Ordering::Acquire) != req.generation {
			continue;
		}
		let finished = Arc::new(AtomicBool::new(false));
		if let Ok((stream, duration)) = open_bytes(
			bytes,
			req.volume_percent,
			generation.clone(),
			req.generation,
			finished.clone(),
		) {
			let deadline = Instant::now() + duration + Duration::from_secs(2);
			while !finished.load(Ordering::Acquire) && Instant::now() < deadline {
				if generation.load(Ordering::Acquire) != req.generation {
					break;
				}
				slot.wait_until_changed(&generation, req.generation, Duration::from_millis(20));
			}
			drop(stream);
		}
	}
}

async fn fetch_bounded(client: &wreq::Client, url: &str) -> Result<Vec<u8>, ()> {
	let response = client.get(url).send().await.map_err(|_| ())?;
	if !response.status().is_success() {
		return Err(());
	}
	if response
		.content_length()
		.is_some_and(|len| len > MAX_SOUNDBOARD_CDN_BYTES as u64)
	{
		return Err(());
	}
	let mut bytes = Vec::new();
	let mut stream = std::pin::pin!(response.bytes_stream());
	while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
		let chunk = chunk.map_err(|_| ())?;
		if bytes.len().saturating_add(chunk.len()) > MAX_SOUNDBOARD_CDN_BYTES {
			return Err(());
		}
		bytes.extend_from_slice(&chunk);
	}
	if bytes.is_empty() {
		return Err(());
	}
	Ok(bytes)
}

fn decode_stereo(
	bytes: Arc<[u8]>,
	target_rate: u32,
	current: &impl Fn() -> bool,
) -> Result<Vec<[f32; 2]>, ()> {
	if bytes.len() > MAX_SOUNDBOARD_CDN_BYTES || !(8000..=192000).contains(&target_rate) {
		return Err(());
	}
	let mut pcm: Vec<f32> = Vec::new();
	let mut source_rate = 0u32;
	let mut source_channels = 0usize;
	crate::audio::decode_stream(
		Box::new(Cursor::new(bytes.to_vec())),
		current,
		&mut |chunk, channels, rate, _| {
			if !matches!(channels, 1 | 2)
				|| !(8000..=96000).contains(&rate)
				|| (source_rate != 0 && source_rate != rate)
				|| (source_channels != 0 && source_channels != channels)
				|| pcm.len() + chunk.len() > rate as usize * channels * MAX_DURATION_SECS
			{
				return Err("Invalid soundboard audio");
			}
			source_rate = rate;
			source_channels = channels;
			pcm.extend(chunk.iter().map(|s| {
				if s.is_finite() {
					s.clamp(-1.0, 1.0)
				} else {
					0.0
				}
			}));
			Ok(())
		},
	)
	.map_err(|_| ())?;
	if !current() || pcm.is_empty() || source_channels == 0 || source_rate == 0 {
		return Err(());
	}
	let frames = pcm.len() / source_channels;
	let out_frames = (frames * target_rate as usize).div_ceil(source_rate as usize);
	Ok((0..out_frames)
		.map(|frame| {
			let pos = frame as f64 * f64::from(source_rate) / f64::from(target_rate);
			let idx = (pos as usize).min(frames - 1);
			let next = (idx + 1).min(frames - 1);
			let frac = (pos - idx as f64) as f32;
			if source_channels == 1 {
				let v = pcm[idx] + (pcm[next] - pcm[idx]) * frac;
				[v, v]
			} else {
				std::array::from_fn(|ch| {
					let a = pcm[idx * 2 + ch];
					let b = pcm[next * 2 + ch];
					a + (b - a) * frac
				})
			}
		})
		.collect())
}

fn open_bytes(
	bytes: Arc<[u8]>,
	volume_percent: u8,
	generation: Arc<AtomicU64>,
	req_gen: u64,
	finished: Arc<AtomicBool>,
) -> Result<(cpal::Stream, Duration), ()> {
	let device = cpal::default_host().default_output_device().ok_or(())?;
	let supported = platform::audio::output_config(
		&device,
		platform::audio::OutputConfigPreference::Notification,
	)
	.map_err(|_| ())?;
	let config = supported.config();
	if !(1..=8).contains(&config.channels) {
		return Err(());
	}
	let samples = decode_stereo(bytes, config.sample_rate, &|| {
		generation.load(Ordering::Acquire) == req_gen
	})?;
	let duration = Duration::from_secs_f64(samples.len() as f64 / f64::from(config.sample_rate));
	let stream = match supported.sample_format() {
		cpal::SampleFormat::F32 => output::<f32>(
			&device,
			config,
			samples,
			volume_percent,
			(generation, req_gen),
			finished,
		),
		cpal::SampleFormat::I16 => output::<i16>(
			&device,
			config,
			samples,
			volume_percent,
			(generation, req_gen),
			finished,
		),
		cpal::SampleFormat::I32 => output::<i32>(
			&device,
			config,
			samples,
			volume_percent,
			(generation, req_gen),
			finished,
		),
		cpal::SampleFormat::U16 => output::<u16>(
			&device,
			config,
			samples,
			volume_percent,
			(generation, req_gen),
			finished,
		),
		_ => return Err(()),
	}
	.map_err(|_| ())?;
	stream.play().map_err(|_| ())?;
	Ok((stream, duration))
}

fn output<T: cpal::SizedSample + cpal::FromSample<f32>>(
	device: &cpal::Device,
	config: cpal::StreamConfig,
	samples: Vec<[f32; 2]>,
	volume_percent: u8,
	(generation, req_gen): (Arc<AtomicU64>, u64),
	finished: Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::Error> {
	let failed = finished.clone();
	let mut position = 0usize;
	let mut end = None;
	let gain = (f32::from(volume_percent) / 100.0).clamp(0.0, 2.0);
	device.build_output_stream(
		config,
		move |data: &mut [T], info| {
			data.fill(T::from_sample(0.0));
			if generation.load(Ordering::Acquire) != req_gen {
				return;
			}
			let timestamp = info.timestamp();
			if end.is_some_and(|e| timestamp.callback >= e) {
				finished.store(true, Ordering::Release);
				return;
			}
			for frame in data.chunks_exact_mut(usize::from(config.channels)) {
				let Some(sample) = samples.get(position) else {
					break;
				};
				if frame.len() == 1 {
					let v = ((sample[0] + sample[1]) * 0.5 * gain).clamp(-1.0, 1.0);
					frame[0] = T::from_sample(v);
				} else {
					for (target, value) in frame.iter_mut().zip(sample) {
						*target = T::from_sample((*value * gain).clamp(-1.0, 1.0));
					}
				}
				position += 1;
			}
			if position == samples.len() && end.is_none() {
				end = timestamp.playback.checked_add(Duration::from_secs_f64(
					data.len() as f64 / f64::from(config.channels) / f64::from(config.sample_rate),
				));
			}
		},
		move |_| {
			failed.store(true, Ordering::Release);
		},
		None,
	)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn cdn_url_and_volume_scaling() {
		assert_eq!(cdn_url(Id(0)), None);
		assert_eq!(
			cdn_url(Id(12345)).as_deref(),
			Some("https://cdn.discordapp.com/soundboard-sounds/12345")
		);
		assert_eq!(effective_volume_percent(1.0, 100), 100);
		assert_eq!(effective_volume_percent(0.5, 200), 100);
		assert_eq!(effective_volume_percent(1.0, 200), 200);
		assert_eq!(effective_volume_percent(1.0, 0), 0);
		assert_eq!(effective_volume_percent(f64::NAN, 80), 80);
	}
}
