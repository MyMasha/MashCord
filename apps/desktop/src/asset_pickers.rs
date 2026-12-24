//! Bounded single-slot local asset pickers (icons, emoji, stickers).
//! Selecting and decoding files stays off the UI thread and never uploads or retains paths.
use eframe::egui;
use image::{AnimationDecoder, GenericImageView, ImageDecoder};
use model::Id;
use std::{
	future::Future,
	io::{Cursor, Read},
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
		mpsc,
	},
};

pub type Scope = (u64, Id, u64);
pub type IconSelected = Result<Option<(String, egui::ColorImage)>, &'static str>;
pub type EmojiPrepared = (String, String, bool, egui::ColorImage);
pub type EmojiSelected = Result<Vec<EmojiPrepared>, &'static str>;
pub type StickerPrepared = (String, String, Vec<u8>, egui::ColorImage);
pub type StickerSelected = Result<Option<StickerPrepared>, &'static str>;
pub type SoundboardPrepared = (String, String, usize);
pub type SoundboardSelected = Result<Option<SoundboardPrepared>, &'static str>;

const MAX_INPUT: usize = 8 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 4096;
const MAX_IMAGE_EDGE: u32 = 4096;
const MAX_DECODE_ALLOC: u64 = 64 * 1024 * 1024;
const MAX_EMOJI_BATCH: usize = 10;

struct Choosing<T> {
	scope: Scope,
	result: mpsc::Receiver<Result<T, &'static str>>,
	cancelled: Arc<AtomicBool>,
}

struct PickerSlot<T> {
	choosing: Option<Choosing<T>>,
}

impl<T> Default for PickerSlot<T> {
	fn default() -> Self {
		Self { choosing: None }
	}
}

impl<T> PickerSlot<T> {
	fn start<Fut, F>(
		&mut self,
		scope: Scope,
		busy_error: &'static str,
		runtime: &tokio::runtime::Handle,
		context: &egui::Context,
		cancelled_value: fn() -> T,
		run: F,
	) -> Result<(), &'static str>
	where
		T: Send + 'static,
		F: FnOnce(Arc<AtomicBool>) -> Fut,
		Fut: Future<Output = Result<T, &'static str>> + Send + 'static,
	{
		if self.choosing.is_some() {
			return Err(busy_error);
		}
		let (send, result) = mpsc::sync_channel(1);
		let cancelled = Arc::new(AtomicBool::new(false));
		let flag = cancelled.clone();
		let task = run(cancelled.clone());
		let context = context.clone();
		runtime.spawn(async move {
			let result = task.await;
			let _ = send.send(if flag.load(Ordering::Acquire) {
				Ok(cancelled_value())
			} else {
				result
			});
			context.request_repaint();
		});
		self.choosing = Some(Choosing {
			scope,
			result,
			cancelled,
		});
		Ok(())
	}

	fn cancel(&self) {
		if let Some(choosing) = &self.choosing {
			choosing.cancelled.store(true, Ordering::Release);
		}
	}

	fn poll_scoped(
		&mut self,
		generation: u64,
		valid: impl FnOnce(Id) -> bool,
		interrupted_error: &'static str,
	) -> Option<(Scope, Result<T, &'static str>)> {
		let choosing = self.choosing.as_ref()?;
		if choosing.scope.0 != generation || !valid(choosing.scope.1) {
			self.cancel();
		}
		let result = match choosing.result.try_recv() {
			Ok(result) => result,
			Err(mpsc::TryRecvError::Empty) => return None,
			Err(mpsc::TryRecvError::Disconnected) => Err(interrupted_error),
		};
		let choosing = self.choosing.take()?;
		(!choosing.cancelled.load(Ordering::Acquire)).then_some((choosing.scope, result))
	}
}

impl<R: Send + 'static> PickerSlot<Option<R>> {
	#[allow(clippy::too_many_arguments)]
	fn start_icon_dialog<P>(
		&mut self,
		scope: Scope,
		busy_error: &'static str,
		interrupted_error: &'static str,
		runtime: &tokio::runtime::Handle,
		context: &egui::Context,
		parent: Arc<winit::window::Window>,
		title: &'static str,
		prepare: P,
	) -> Result<(), &'static str>
	where
		P: FnOnce(&Path, &AtomicBool) -> Result<R, &'static str> + Send + 'static,
	{
		self.start(
			scope,
			busy_error,
			runtime,
			context,
			|| None,
			move |flag| {
				let dialog = platform::save::icon_source(parent, title);
				async move {
					match dialog.await {
						Some(path) if !flag.load(Ordering::Acquire) => {
							let decode_flag = flag.clone();
							tokio::task::spawn_blocking(move || {
								if decode_flag.load(Ordering::Acquire) {
									Ok(None)
								} else {
									prepare(&path, &decode_flag).map(Some)
								}
							})
							.await
							.unwrap_or(Err(interrupted_error))
						}
						_ => Ok(None),
					}
				}
			},
		)
	}
}

impl<T> Drop for PickerSlot<T> {
	fn drop(&mut self) {
		self.cancel();
	}
}

/// One explicit square icon selection (group icon, server icon, avatar, role icon).
#[derive(Default)]
pub struct IconPicker {
	slot: PickerSlot<Option<(String, egui::ColorImage)>>,
}

impl IconPicker {
	const INTERRUPTED: &'static str = "Image preparation interrupted; choose it again";

	pub fn start(
		&mut self,
		scope: Scope,
		runtime: &tokio::runtime::Handle,
		context: &egui::Context,
		parent: Arc<winit::window::Window>,
		title: &'static str,
		output_edge: u32,
	) -> Result<(), &'static str> {
		self.slot.start_icon_dialog(
			scope,
			"Close the previous image picker first",
			Self::INTERRUPTED,
			runtime,
			context,
			parent,
			title,
			move |path, _| read_icon(path, output_edge),
		)
	}

	pub fn cancel(&self) {
		self.slot.cancel();
	}

	pub fn poll(&mut self, state: &client_core::State) -> Option<(Scope, IconSelected)> {
		self.poll_scoped(state.generation, |id| state.is_group_dm(id))
	}

	pub fn poll_server(&mut self, state: &client_core::State) -> Option<(Scope, IconSelected)> {
		self.poll_scoped(state.generation, |id| {
			state.server_settings.guild == Some(id) && state.can_manage_guild(id)
		})
	}

	pub(crate) fn poll_scoped(
		&mut self,
		generation: u64,
		valid: impl FnOnce(Id) -> bool,
	) -> Option<(Scope, IconSelected)> {
		self.slot.poll_scoped(generation, valid, Self::INTERRUPTED)
	}
}

/// One explicit profile banner selection (PNG, JPEG, WebP, or GIF up to 8 MB input, <= 1 MiB encoded).
#[derive(Default)]
pub struct BannerPicker {
	slot: PickerSlot<Option<(String, egui::ColorImage)>>,
}

impl BannerPicker {
	const INTERRUPTED: &'static str = "Banner preparation interrupted; choose it again";

	pub fn start(
		&mut self,
		scope: Scope,
		runtime: &tokio::runtime::Handle,
		context: &egui::Context,
		parent: Arc<winit::window::Window>,
		title: &'static str,
	) -> Result<(), &'static str> {
		self.slot.start_icon_dialog(
			scope,
			"Close the previous banner picker first",
			Self::INTERRUPTED,
			runtime,
			context,
			parent,
			title,
			read_banner,
		)
	}

	pub fn cancel(&self) {
		self.slot.cancel();
	}

	pub(crate) fn poll_scoped(
		&mut self,
		generation: u64,
		valid: impl FnOnce(Id) -> bool,
	) -> Option<(Scope, IconSelected)> {
		self.slot.poll_scoped(generation, valid, Self::INTERRUPTED)
	}
}

/// Bounded local emoji preparation (up to 10 static or animated images).
#[derive(Default)]
pub struct EmojiUpload {
	slot: PickerSlot<Vec<EmojiPrepared>>,
}

impl EmojiUpload {
	const INTERRUPTED: &'static str = "Emoji preparation interrupted; choose the images again";

	pub fn start(
		&mut self,
		scope: Scope,
		paths: Vec<PathBuf>,
		runtime: &tokio::runtime::Handle,
		context: &egui::Context,
		parent: Arc<winit::window::Window>,
	) -> Result<(), &'static str> {
		if self.slot.choosing.is_some() {
			return Err("Close the previous emoji picker first");
		}
		if paths.len() > MAX_EMOJI_BATCH {
			return Err("Choose at most 10 emoji at a time");
		}
		self.slot.start(
			scope,
			"Close the previous emoji picker first",
			runtime,
			context,
			Vec::new,
			move |flag| {
				let dialog = paths
					.is_empty()
					.then(|| platform::save::emoji_sources(parent));
				async move {
					let paths = match dialog {
						Some(dialog) => dialog.await.unwrap_or_default(),
						None => paths,
					};
					let decode_flag = flag.clone();
					tokio::task::spawn_blocking(move || {
						if paths.len() > MAX_EMOJI_BATCH {
							return Err("Choose at most 10 emoji at a time");
						}
						let mut prepared = Vec::new();
						for path in paths {
							if decode_flag.load(Ordering::Acquire) {
								return Ok(Vec::new());
							}
							prepared.push(read_emoji(&path, &decode_flag)?);
						}
						Ok(prepared)
					})
					.await
					.unwrap_or(Err(Self::INTERRUPTED))
				}
			},
		)
	}

	pub fn cancel(&self) {
		self.slot.cancel();
	}

	pub fn poll(
		&mut self,
		generation: u64,
		valid: impl FnOnce(Id) -> bool,
	) -> Option<(Scope, EmojiSelected)> {
		self.slot.poll_scoped(generation, valid, Self::INTERRUPTED)
	}
}

/// One bounded local sticker preparation job; selecting a file never uploads it.
#[derive(Default)]
pub struct StickerUpload {
	slot: PickerSlot<Option<StickerPrepared>>,
}

impl StickerUpload {
	const INTERRUPTED: &'static str = "Sticker preparation interrupted; choose it again";

	pub fn start(
		&mut self,
		scope: Scope,
		runtime: &tokio::runtime::Handle,
		context: &egui::Context,
		parent: Arc<winit::window::Window>,
	) -> Result<(), &'static str> {
		self.slot.start_icon_dialog(
			scope,
			"Close the previous sticker picker first",
			Self::INTERRUPTED,
			runtime,
			context,
			parent,
			"Choose sticker artwork",
			read_sticker,
		)
	}

	pub fn cancel(&self) {
		self.slot.cancel();
	}

	pub fn poll(
		&mut self,
		generation: u64,
		valid: impl FnOnce(Id) -> bool,
	) -> Option<(Scope, StickerSelected)> {
		self.slot.poll_scoped(generation, valid, Self::INTERRUPTED)
	}
}

/// One bounded local soundboard audio clip picker (MP3/Ogg <= 512 KiB).
#[derive(Default)]
pub struct SoundboardUpload {
	slot: PickerSlot<Option<SoundboardPrepared>>,
}

impl SoundboardUpload {
	const INTERRUPTED: &'static str = "Soundboard audio preparation interrupted; choose it again";

	pub fn start(
		&mut self,
		scope: Scope,
		runtime: &tokio::runtime::Handle,
		context: &egui::Context,
		parent: Arc<winit::window::Window>,
	) -> Result<(), &'static str> {
		self.slot.start(
			scope,
			"Close the previous audio picker first",
			runtime,
			context,
			|| None,
			move |flag| {
				let dialog = platform::save::soundboard_source(parent);
				async move {
					match dialog.await {
						Some(path) if !flag.load(Ordering::Acquire) => {
							let decode_flag = flag.clone();
							tokio::task::spawn_blocking(move || {
								if decode_flag.load(Ordering::Acquire) {
									Ok(None)
								} else {
									read_soundboard(&path).map(Some)
								}
							})
							.await
							.unwrap_or(Err(Self::INTERRUPTED))
						}
						_ => Ok(None),
					}
				}
			},
		)
	}

	pub fn cancel(&self) {
		self.slot.cancel();
	}

	pub fn poll(
		&mut self,
		generation: u64,
		valid: impl FnOnce(Id) -> bool,
	) -> Option<(Scope, SoundboardSelected)> {
		self.slot.poll_scoped(generation, valid, Self::INTERRUPTED)
	}
}

fn read_soundboard(path: &Path) -> Result<SoundboardPrepared, &'static str> {
	let bytes = read_bounded_file(
		path,
		false,
		ReadErrors {
			open: "Could not open the chosen audio file",
			non_regular: "Choose a regular MP3 or Ogg audio file",
			size: "Choose an audio file up to 512 KB",
			read: "Could not read the chosen audio file",
			oversized: "Choose an audio file up to 512 KB",
		},
	)?;
	if bytes.len() > model::server_extras::MAX_SOUNDBOARD_AUDIO_BYTES {
		return Err("Soundboard clips must be at most 512 KB");
	}
	let uri = discord_protocol::server_extras::soundboard_data_uri(&bytes)
		.ok_or("Unsupported audio file; choose an MP3 or Ogg clip up to 512 KB")?;
	let mut name: String = path
		.file_stem()
		.and_then(|stem| stem.to_str())
		.unwrap_or("sound")
		.chars()
		.filter(|ch| !ch.is_control())
		.take(32)
		.collect();
	if name.trim().chars().count() < 2 {
		name = "sound".into();
	}
	Ok((name, uri, bytes.len()))
}

struct ReadErrors {
	open: &'static str,
	non_regular: &'static str,
	size: &'static str,
	read: &'static str,
	oversized: &'static str,
}

fn read_bounded_file(
	path: &Path,
	check_path: bool,
	errors: ReadErrors,
) -> Result<Vec<u8>, &'static str> {
	if check_path
		&& (!path.is_absolute() || path.as_os_str().as_encoded_bytes().len() > MAX_PATH_BYTES)
	{
		return Err("Choose a local image with a supported path");
	}
	let metadata = std::fs::symlink_metadata(path).map_err(|_| errors.open)?;
	if !metadata.is_file() || metadata.file_type().is_symlink() {
		return Err(errors.non_regular);
	}
	if metadata.len() == 0 || metadata.len() > MAX_INPUT as u64 {
		return Err(errors.size);
	}
	let mut bytes = Vec::with_capacity(metadata.len() as usize);
	std::fs::File::open(path)
		.map_err(|_| errors.open)?
		.take(MAX_INPUT as u64 + 1)
		.read_to_end(&mut bytes)
		.map_err(|_| errors.read)?;
	if bytes.len() > MAX_INPUT {
		return Err(errors.oversized);
	}
	Ok(bytes)
}

fn image_limits() -> image::Limits {
	let mut limits = image::Limits::default();
	limits.max_image_width = Some(MAX_IMAGE_EDGE);
	limits.max_image_height = Some(MAX_IMAGE_EDGE);
	limits.max_alloc = Some(MAX_DECODE_ALLOC);
	limits
}

fn rgba_preview(pixels: &image::RgbaImage) -> egui::ColorImage {
	egui::ColorImage::from_rgba_unmultiplied(
		[pixels.width() as usize, pixels.height() as usize],
		pixels.as_raw(),
	)
}

fn read_icon(path: &Path, output_edge: u32) -> Result<(String, egui::ColorImage), &'static str> {
	let bytes = read_bounded_file(
		path,
		false,
		ReadErrors {
			open: "Could not open the chosen image",
			non_regular: "Choose a regular image file",
			size: "Choose an image up to 8 MB",
			read: "Could not read the chosen image",
			oversized: "Choose an image up to 8 MB",
		},
	)?;
	decode_image(&bytes, output_edge, true)
}

fn read_banner(
	path: &Path,
	cancelled: &AtomicBool,
) -> Result<(String, egui::ColorImage), &'static str> {
	let bytes = read_bounded_file(
		path,
		false,
		ReadErrors {
			open: "Could not open the chosen banner image",
			non_regular: "Choose a regular image file",
			size: "Choose an image up to 8 MB",
			read: "Could not read the chosen banner image",
			oversized: "Choose an image up to 8 MB",
		},
	)?;
	if cancelled.load(Ordering::Acquire) {
		return Err("Banner preparation cancelled");
	}
	decode_banner(&bytes)
}

fn decode_banner(bytes: &[u8]) -> Result<(String, egui::ColorImage), &'static str> {
	const MAX_BANNER_RAW: usize = discord_protocol::user_settings::MAX_PROFILE_BANNER_RAW_BYTES;
	if bytes.len() > MAX_INPUT {
		return Err("Choose an image up to 8 MB");
	}
	let is_gif = bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a");
	if is_gif && bytes.len() <= MAX_BANNER_RAW {
		let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))
			.map_err(|_| "Invalid GIF banner image")?;
		decoder
			.set_limits(image_limits())
			.map_err(|_| "GIF banner is too large")?;
		let first = decoder
			.into_frames()
			.next()
			.ok_or("GIF has no frames")?
			.map_err(|_| "Invalid GIF animation")?
			.into_buffer();
		let thumb = image::imageops::thumbnail(&first, 680, 240);
		let preview = rgba_preview(&thumb);
		let uri = discord_protocol::user_settings::banner_data_uri(bytes, "image/gif")
			.ok_or("Prepared banner exceeds 1 MB; choose a smaller image")?;
		return Ok((uri, preview));
	}
	let mut reader = image::ImageReader::new(Cursor::new(bytes))
		.with_guessed_format()
		.map_err(|_| "Choose a PNG, JPEG, GIF or WebP image")?;
	reader.limits(image_limits());
	let decoded = reader
		.decode()
		.map_err(|_| "Image is unsupported or too large; use at most 4096 × 4096 pixels")?;
	let resized = image::DynamicImage::ImageRgba8(image::imageops::thumbnail(
		&decoded.to_rgba8(),
		decoded.width().min(960),
		decoded.height().min(384),
	));
	let preview_img = image::imageops::thumbnail(&resized.to_rgba8(), 680, 240);
	let preview = rgba_preview(&preview_img);
	let mut png = Cursor::new(Vec::new());
	if resized.write_to(&mut png, image::ImageFormat::Png).is_ok()
		&& png.get_ref().len() <= MAX_BANNER_RAW
		&& let Some(uri) =
			discord_protocol::user_settings::banner_data_uri(png.get_ref(), "image/png")
	{
		return Ok((uri, preview));
	}
	let rgb = resized.to_rgb8();
	let mut jpeg = Vec::new();
	let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85);
	encoder
		.encode_image(&rgb)
		.map_err(|_| "Could not prepare the banner image")?;
	let uri = discord_protocol::user_settings::banner_data_uri(&jpeg, "image/jpeg")
		.ok_or("Prepared banner exceeds 1 MB; choose a simpler image")?;
	Ok((uri, preview))
}

fn read_emoji(path: &Path, cancelled: &AtomicBool) -> Result<EmojiPrepared, &'static str> {
	let bytes = read_bounded_file(
		path,
		true,
		ReadErrors {
			open: "Could not open the chosen emoji",
			non_regular: "Choose regular image files up to 8 MB",
			size: "Choose regular image files up to 8 MB",
			read: "Could not read the chosen emoji",
			oversized: "Choose images up to 8 MB",
		},
	)?;
	let gif = bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a");
	let (uri, preview) = if gif {
		if bytes.len() > 256 * 1024 {
			return Err("Animated emoji must be at most 256 KB");
		}
		let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(&bytes))
			.map_err(|_| "Invalid GIF image")?;
		decoder
			.set_limits(image_limits())
			.map_err(|_| "GIF image is too large")?;
		let mut preview = None;
		let mut total = 0usize;
		for (index, frame) in decoder.into_frames().enumerate() {
			if cancelled.load(Ordering::Acquire) {
				return Err("Emoji preparation cancelled");
			}
			if index >= 120 {
				return Err("Choose a GIF with at most 120 frames");
			}
			let frame = frame.map_err(|_| "Invalid GIF animation")?.into_buffer();
			total = total.saturating_add(frame.as_raw().len());
			if total > MAX_DECODE_ALLOC as usize {
				return Err("Choose a smaller GIF animation");
			}
			if preview.is_none() {
				let pixels = image::imageops::thumbnail(&frame, 128, 128);
				preview = Some(rgba_preview(&pixels));
			}
		}
		(
			discord_protocol::server_admin::emoji_data_uri(&bytes, true)
				.ok_or("Invalid emoji image")?,
			preview.ok_or("GIF has no frames")?,
		)
	} else {
		decode_image(&bytes, 128, false)?
	};
	let mut name: String = path
		.file_stem()
		.and_then(|name| name.to_str())
		.unwrap_or("emoji")
		.chars()
		.filter(|c| c.is_ascii_alphanumeric() || *c == '_')
		.take(32)
		.collect();
	if name.len() < 2 {
		name = "emoji".into();
	}
	Ok((name, uri, gif, preview))
}

fn read_sticker(path: &Path, cancelled: &AtomicBool) -> Result<StickerPrepared, &'static str> {
	let input = read_bounded_file(
		path,
		true,
		ReadErrors {
			open: "Could not open the chosen sticker artwork",
			non_regular: "Choose a regular PNG, JPEG or WebP image up to 8 MB",
			size: "Choose a regular PNG, JPEG or WebP image up to 8 MB",
			read: "Could not read the chosen sticker artwork",
			oversized: "Choose a regular PNG, JPEG or WebP image up to 8 MB",
		},
	)?;
	if cancelled.load(Ordering::Acquire) {
		return Err("Sticker preparation cancelled");
	}
	let (file, preview) = decode_png(&input, 320, true, 512 * 1024)
		.map_err(|_| "Use a static PNG, JPEG or WebP image that can fit within 512 KB")?;
	let mut name: String = path
		.file_stem()
		.and_then(|name| name.to_str())
		.unwrap_or("sticker")
		.chars()
		.filter(|character| !character.is_control())
		.take(30)
		.collect();
	if name.trim().is_empty() {
		name = "sticker".into();
	}
	Ok((name, "sticker.png".into(), file, preview))
}

fn decode_image(
	bytes: &[u8],
	output_edge: u32,
	square: bool,
) -> Result<(String, egui::ColorImage), &'static str> {
	let (png, preview) = decode_png(bytes, output_edge, square, 256 * 1024)?;
	let uri = discord_protocol::group_actions::icon_data_uri(&png)
		.ok_or("Prepared icon exceeds 256 KB; choose a simpler image")?;
	Ok((uri, preview))
}

fn decode_png(
	bytes: &[u8],
	output_edge: u32,
	square: bool,
	max_output: usize,
) -> Result<(Vec<u8>, egui::ColorImage), &'static str> {
	if bytes.len() > MAX_INPUT {
		return Err("Choose an image up to 8 MB");
	}
	let mut reader = image::ImageReader::new(Cursor::new(bytes))
		.with_guessed_format()
		.map_err(|_| "Choose a PNG, JPEG, GIF or WebP image")?;
	reader.limits(image_limits());
	let image = reader
		.decode()
		.map_err(|_| "Image is unsupported or too large; use at most 4096 × 4096 pixels")?;
	let edge = image.width().min(image.height());
	let crop = if square {
		image.view(
			(image.width() - edge) / 2,
			(image.height() - edge) / 2,
			edge,
			edge,
		)
	} else {
		image.view(0, 0, image.width(), image.height())
	};
	let image = image::DynamicImage::ImageRgba8(image::imageops::thumbnail(
		&*crop,
		crop.width().min(output_edge.clamp(1, 512)),
		crop.height().min(output_edge.clamp(1, 512)),
	));
	let mut png = Cursor::new(Vec::new());
	image
		.write_to(&mut png, image::ImageFormat::Png)
		.map_err(|_| "Could not prepare the icon")?;
	if png.get_ref().len() > max_output {
		return Err("Prepared image is too large; choose a simpler image");
	}
	let pixels = image.into_rgba8();
	let preview = rgba_preview(&pixels);
	Ok((png.into_inner(), preview))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn icon_decode_is_square_bounded_and_rejects_invalid_input() {
		let mut png = Cursor::new(Vec::new());
		image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
			512,
			320,
			image::Rgba([255, 0, 0, 255]),
		))
		.write_to(&mut png, image::ImageFormat::Png)
		.unwrap();
		let (uri, preview) = decode_image(png.get_ref(), 256, true).unwrap();
		assert_eq!(preview.resolution(), [256, 256]);
		assert!(uri.starts_with("data:image/png;base64,"));
		assert!(decode_image(b"invalid", 256, true).is_err());
		assert!(decode_image(&vec![0; MAX_INPUT + 1], 256, true).is_err());
		png = Cursor::new(Vec::new());
		image::DynamicImage::new_rgba8(4097, 1)
			.write_to(&mut png, image::ImageFormat::Png)
			.unwrap();
		assert!(decode_image(png.get_ref(), 256, true).is_err());
	}

	#[test]
	fn stale_picker_retains_single_slot_until_completion_and_discards_result() {
		let (send, result) = mpsc::sync_channel(1);
		let mut picker = IconPicker {
			slot: PickerSlot {
				choosing: Some(Choosing {
					scope: (1, Id(1), 1),
					result,
					cancelled: Arc::new(AtomicBool::new(false)),
				}),
			},
		};
		let state = client_core::State::default();
		assert!(picker.poll(&state).is_none());
		assert!(
			picker
				.slot
				.choosing
				.as_ref()
				.unwrap()
				.cancelled
				.load(Ordering::Acquire)
		);
		send.send(Err("old result")).unwrap();
		assert!(picker.poll(&state).is_none());
		assert!(picker.slot.choosing.is_none());
		let mut state = test_support::chat_demo_state();
		let mut group = state.channels[0].clone();
		group.id = Id(987);
		group.guild = None;
		group.kind = 3;
		state.channels.push(group);
		state.invalidate_navigation();
		let scope = (state.generation, Id(987), 2);
		let (send, result) = mpsc::sync_channel(1);
		picker.slot.choosing = Some(Choosing {
			scope,
			result,
			cancelled: Arc::new(AtomicBool::new(false)),
		});
		send.send(Ok(None)).unwrap();
		let (received_scope, result) = picker.poll(&state).unwrap();
		assert_eq!(received_scope, scope);
		assert!(result.unwrap().is_none());
	}

	#[test]
	fn prepared_sticker_is_bounded_square_png() {
		let root = std::env::temp_dir().join("mashcord-sticker-upload-test.png");
		let mut source = Cursor::new(Vec::new());
		image::DynamicImage::new_rgba8(640, 400)
			.write_to(&mut source, image::ImageFormat::Png)
			.unwrap();
		std::fs::write(&root, source.into_inner()).unwrap();
		let (_, filename, bytes, preview) = read_sticker(&root, &AtomicBool::new(false)).unwrap();
		assert_eq!(filename, "sticker.png");
		assert_eq!(preview.resolution(), [320, 320]);
		assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() <= 512 * 1024);
		std::fs::remove_file(root).unwrap();
	}

	#[test]
	fn read_bounded_file_rejects_relative_empty_and_oversized_paths() {
		let errors = || ReadErrors {
			open: "open",
			non_regular: "non_regular",
			size: "size",
			read: "read",
			oversized: "oversized",
		};
		assert!(read_bounded_file(Path::new("relative.png"), true, errors()).is_err());
		let empty = std::env::temp_dir().join("mashcord-asset-picker-empty-test.png");
		std::fs::write(&empty, []).unwrap();
		assert_eq!(
			read_bounded_file(&empty, true, errors()).unwrap_err(),
			"size"
		);
		std::fs::remove_file(&empty).unwrap();
		#[cfg(unix)]
		{
			let target = std::env::temp_dir().join("mashcord-asset-picker-target-test.png");
			let link = std::env::temp_dir().join("mashcord-asset-picker-link-test.png");
			let _ = std::fs::remove_file(&link);
			std::fs::write(&target, b"x").unwrap();
			std::os::unix::fs::symlink(&target, &link).unwrap();
			assert_eq!(
				read_bounded_file(&link, true, errors()).unwrap_err(),
				"non_regular"
			);
			let _ = std::fs::remove_file(&link);
			let _ = std::fs::remove_file(&target);
		}
	}
}
