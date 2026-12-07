//! Bounded attachment metadata. Image bytes use the shared client media cache.
use crate::{EmbedMedia, Id};
use serde::{Deserialize, Serialize};

pub const MAX_ATTACHMENTS: usize = 10;
pub const MAX_ATTACHMENT_BYTES: usize = 64 * 1024;
pub const MAX_UPLOAD_FILENAME_BYTES: usize = 256;
pub const MAX_ATTACHMENT_DESCRIPTION_CHARS: usize = 1024;
pub const MAX_ATTACHMENT_DESCRIPTION_BYTES: usize = 1024;
pub const SPOILER_PREFIX: &str = "SPOILER_";

/// Pre-send metadata for one staged file in the composer or forum upload tray.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StagedAttachment {
	pub filename: String,
	pub bytes: u64,
	pub spoiler: bool,
	pub description: String,
}

impl StagedAttachment {
	pub fn new(filename: impl Into<String>, bytes: u64) -> Self {
		Self {
			filename: filename.into(),
			bytes,
			spoiler: false,
			description: String::new(),
		}
	}

	/// Wire filename sent to Discord, prefixing `SPOILER_` once when marked as spoiler.
	pub fn wire_filename(&self) -> String {
		wire_attachment_filename(&self.filename, self.spoiler)
	}
}

/// Wire filename sent to Discord: adds `SPOILER_` if `spoiler` is true and the name does not
/// already start with `SPOILER_`.
pub fn wire_attachment_filename(filename: &str, spoiler: bool) -> String {
	if spoiler && !filename.starts_with(SPOILER_PREFIX) {
		format!("{SPOILER_PREFIX}{filename}")
	} else {
		filename.to_owned()
	}
}

/// Generates a randomized lowercase alphanumeric upload filename from 8 random bytes,
/// preserving any safe ASCII alphanumeric extension and the `SPOILER_` prefix.
pub fn anonymise_upload_filename(filename: &str, spoiler: bool, random: &[u8; 8]) -> String {
	const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
	const STEM_LEN: usize = 12;
	let is_spoiler = spoiler || filename.starts_with(SPOILER_PREFIX);
	let bare = filename.strip_prefix(SPOILER_PREFIX).unwrap_or(filename);
	let ext = bare.rsplit_once('.').and_then(|(stem, ext)| {
		(!stem.is_empty()
			&& !ext.is_empty()
			&& ext.len() <= 32
			&& ext.bytes().all(|b| b.is_ascii_alphanumeric()))
		.then_some(ext)
	});
	let mut value = u64::from_le_bytes(*random);
	let mut stem = String::with_capacity(STEM_LEN);
	for _ in 0..STEM_LEN {
		stem.push(char::from(ALPHABET[(value % 36) as usize]));
		value /= 36;
	}
	let prefix = if is_spoiler { SPOILER_PREFIX } else { "" };
	match ext {
		Some(ext) => format!("{prefix}{stem}.{ext}"),
		None => format!("{prefix}{stem}"),
	}
}

/// Sanitize alt-text description for Discord's documented 1024-char / 1024-byte limit,
/// stripping control characters and clamping on a valid UTF-8 codepoint boundary.
pub fn sanitize_attachment_description(raw: &str) -> String {
	let mut out = String::new();
	let mut chars = 0usize;
	for ch in raw.chars() {
		if ch.is_control() {
			continue;
		}
		if chars >= MAX_ATTACHMENT_DESCRIPTION_CHARS
			|| out.len() + ch.len_utf8() > MAX_ATTACHMENT_DESCRIPTION_BYTES
		{
			break;
		}
		out.push(ch);
		chars += 1;
	}
	out.trim().to_owned()
}

fn strip_forbidden_filename_chars(raw: &str) -> String {
	raw.chars()
		.filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':'))
		.collect()
}

/// Sanitize a user-edited upload filename, rejecting path separators and control characters,
/// preserving the original extension when omitted, and clamping to [`MAX_UPLOAD_FILENAME_BYTES`].
pub fn sanitize_upload_filename(raw: &str, original: &str) -> Option<String> {
	let cleaned = strip_forbidden_filename_chars(raw);
	let trimmed = cleaned.trim();
	if trimmed.is_empty() || matches!(trimmed, "." | "..") {
		return None;
	}
	let orig_ext = original
		.rsplit_once('.')
		.and_then(|(stem, ext)| (!stem.is_empty()).then_some(ext))
		.map(strip_forbidden_filename_chars)
		.map(|ext| ext.trim().to_owned())
		.filter(|ext| !ext.is_empty());
	let mut candidate = match orig_ext {
		Some(ext) => {
			let base = trimmed.trim_end_matches('.');
			if base.is_empty() || matches!(base, "." | "..") {
				return None;
			}
			let has_ext = base
				.rsplit_once('.')
				.is_some_and(|(stem, suffix)| !stem.is_empty() && !suffix.is_empty());
			if has_ext {
				base.to_owned()
			} else {
				format!("{base}.{ext}")
			}
		}
		None => trimmed.to_owned(),
	};
	if matches!(candidate.as_str(), "." | "..") {
		return None;
	}
	if candidate.len() > MAX_UPLOAD_FILENAME_BYTES {
		if let Some((stem, ext)) = candidate.rsplit_once('.')
			&& !stem.is_empty()
			&& !ext.is_empty()
			&& ext.len() + 1 < MAX_UPLOAD_FILENAME_BYTES
		{
			let max_stem = MAX_UPLOAD_FILENAME_BYTES - ext.len() - 1;
			let truncated_stem = crate::validation::truncate_utf8_str(stem, max_stem).trim_end();
			if truncated_stem.is_empty() {
				return None;
			}
			candidate = format!("{truncated_stem}.{ext}");
		} else {
			let truncated =
				crate::validation::truncate_utf8_str(&candidate, MAX_UPLOAD_FILENAME_BYTES).trim();
			if truncated.is_empty() || matches!(truncated, "." | "..") {
				return None;
			}
			candidate = truncated.to_owned();
		}
	}
	Some(candidate)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Attachment {
	pub id: Id,
	pub filename: String,
	pub description: Option<String>,
	pub content_type: Option<String>,
	pub size: u64,
	pub media: EmbedMedia,
	pub spoiler: bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub duration_ms: Option<u32>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub waveform: Vec<u8>,
}
/// Audio-only extensions. They win over a `video/*` MIME type, which Discord can report for
/// MP4-family audio such as `.m4a`.
const AUDIO_EXTENSIONS: [&str; 7] = ["mp3", "wav", "ogg", "opus", "m4a", "aac", "flac"];
const VIDEO_EXTENSIONS: [&str; 6] = ["mov", "mp4", "webm", "mkv", "avi", "m4v"];
const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "avif"];
const IMAGE_MIME_TYPES: [&str; 7] = [
	"image/png",
	"image/jpeg",
	"image/webp",
	"image/gif",
	"image/avif",
	"image/heic",
	"image/heif",
];
const AUDIO_MIME_TYPES: [&str; 15] = [
	"audio/mpeg",
	"audio/mp3",
	"audio/wav",
	"audio/x-wav",
	"audio/wave",
	"audio/ogg",
	"audio/opus",
	"audio/mp4",
	"audio/m4a",
	"audio/x-m4a",
	"audio/aac",
	"audio/x-aac",
	"audio/aacp",
	"audio/flac",
	"audio/x-flac",
];

fn mime_essence(kind: &str) -> &str {
	kind.split(';').next().unwrap_or(kind).trim()
}

fn has_extension(filename: &str, extensions: &[&str]) -> bool {
	filename.rsplit_once('.').is_some_and(|(_, extension)| {
		extensions
			.iter()
			.any(|kind| extension.eq_ignore_ascii_case(kind))
	})
}

impl Attachment {
	fn audio_extension(&self) -> bool {
		has_extension(&self.filename, &AUDIO_EXTENSIONS)
	}
	pub fn is_video(&self) -> bool {
		if self.audio_extension() {
			return false;
		}
		// Metadata selects the player; the native decoder validates the container and codec.
		has_extension(&self.filename, &VIDEO_EXTENSIONS)
			|| self.content_type.as_deref().is_some_and(|kind| {
				mime_essence(kind)
					.get(..6)
					.is_some_and(|prefix| prefix.eq_ignore_ascii_case("video/"))
			})
	}
	pub fn is_voice_message(&self) -> bool {
		self.filename
			.trim_start_matches(SPOILER_PREFIX)
			.eq_ignore_ascii_case("voice-message.ogg")
			|| (!self.waveform.is_empty() && self.is_audio())
	}
	pub fn is_audio(&self) -> bool {
		// Metadata only selects the preview; playback validates the actual bytes.
		self.audio_extension()
			|| self.content_type.as_deref().is_some_and(|kind| {
				let kind = mime_essence(kind);
				AUDIO_MIME_TYPES
					.iter()
					.any(|supported| kind.eq_ignore_ascii_case(supported))
			})
	}
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.filename.capacity()
			+ crate::validation::opt_str_capacity(&self.description)
			+ crate::validation::opt_str_capacity(&self.content_type)
			+ self.waveform.capacity()
			+ self.media.bytes()
	}
	pub fn is_image(&self) -> bool {
		if self.is_audio() || self.is_video() {
			return false;
		}
		// Discord can upload HEIC as a generic file without image dimensions or MIME.
		if has_extension(&self.filename, &["heic", "heif"]) {
			return true;
		}
		if let Some(kind) = self.content_type.as_deref() {
			let kind = mime_essence(kind);
			IMAGE_MIME_TYPES
				.iter()
				.any(|supported| kind.eq_ignore_ascii_case(supported))
		} else {
			has_extension(&self.filename, &IMAGE_EXTENSIONS)
		}
	}
}
pub fn attachment_bytes(attachments: &[Attachment]) -> usize {
	attachments.iter().map(Attachment::bytes).sum()
}
pub fn valid_attachments(attachments: &[Attachment]) -> bool {
	attachments.len() <= MAX_ATTACHMENTS
		&& attachment_bytes(attachments) <= MAX_ATTACHMENT_BYTES
		&& attachments.iter().all(|a| {
			a.waveform.len() <= 256
				&& a.duration_ms.is_none_or(|duration| duration <= 600_000)
				&& a.filename.len() <= 1024
				&& a.description.as_ref().is_none_or(|s| s.len() <= 4096)
				&& a.content_type.as_ref().is_none_or(|s| s.len() <= 128)
				&& a.media.valid()
		})
}

#[cfg(test)]
mod audio_tests {
	use super::*;
	#[test]
	fn video_detection_uses_mime_and_case_insensitive_extension() {
		{
			let mut file = Attachment {
				id: Id(1),
				filename: String::new(),
				description: None,
				content_type: None,
				size: 32,
				media: EmbedMedia::default(),
				spoiler: false,
				duration_ms: None,
				waveform: Vec::new(),
			};
			for filename in [
				"CLIP.MOV",
				"clip.Mp4",
				"clip.webm",
				"clip.mkv",
				"clip.avi",
				"clip.m4v",
			] {
				file.filename = filename.into();
				for kind in [None, Some("application/octet-stream"), Some("image/jpeg")] {
					file.content_type = kind.map(str::to_owned);
					assert!(file.is_video(), "{filename}: {kind:?}");
					assert!(!file.is_image());
				}
			}
			file.filename = "clip".into();
			file.content_type = Some(" Video/Quicktime; codecs=avc1 ".into());
			assert!(file.is_video());
			file.filename = "clip.mov.exe".into();
			file.content_type = None;
			assert!(!file.is_video());
		}
		{
			let mut file = Attachment {
				duration_ms: None,
				waveform: Vec::new(),
				id: Id(1),
				filename: "TRACK.MP3".into(),
				description: None,
				content_type: None,
				size: 32,
				media: EmbedMedia::default(),
				spoiler: false,
			};
			for filename in [
				"TRACK.MP3",
				"track.WaV",
				"voice-message.ogg",
				"track.opus",
				"Memo.M4A",
				"track.aac",
				"track.flac",
			] {
				file.filename = filename.into();
				for kind in [
					None,
					Some(""),
					Some("application/octet-stream"),
					Some("text/plain"),
					Some("audio/ogg"),
					Some("image/jpeg"),
					Some("video/mp4"),
				] {
					file.content_type = kind.map(str::to_owned);
					assert!(file.is_audio(), "{filename}: {kind:?}");
					assert!(!file.is_image());
					assert!(
						!file.is_video(),
						"audio extensions win: {filename}: {kind:?}"
					);
				}
			}
			file.filename = "attachment".into();
			for kind in [
				"audio/mpeg",
				"audio/mp3",
				"Audio/Wav; codec=pcm",
				"audio/x-wav",
				"audio/wave",
				"audio/mp4",
				"audio/x-m4a",
				"audio/aac",
				"audio/x-flac",
			] {
				file.content_type = Some(kind.into());
				assert!(file.is_audio());
				assert!(!file.is_image());
			}
			for (filename, kind, image) in [
				("track.mp3.exe", None, false),
				("picture.jpg", Some("image/jpeg"), true),
				("picture", Some(" Image/PNG; charset=binary "), true),
				("picture.png", None, true),
			] {
				file.filename = filename.into();
				file.content_type = kind.map(str::to_owned);
				assert!(!file.is_audio());
				assert_eq!(file.is_image(), image);
			}
		}
	}

	#[test]
	fn staged_upload_sanitization_enforces_bounds_extension_and_spoiler_prefix() {
		assert_eq!(
			sanitize_upload_filename("sunset", "photo.png").as_deref(),
			Some("sunset.png")
		);
		assert_eq!(
			sanitize_upload_filename("sunset.webp", "photo.png").as_deref(),
			Some("sunset.webp")
		);
		assert_eq!(
			sanitize_upload_filename("  bad/name\\with:ctrl\n\x00  ", "clip.mp4").as_deref(),
			Some("badnamewithctrl.mp4")
		);
		assert_eq!(sanitize_upload_filename("   ", "photo.png"), None);
		assert_eq!(sanitize_upload_filename("..", "photo.png"), None);
		assert_eq!(sanitize_upload_filename(".", "photo.png"), None);

		let long_name = format!("{}.png", "é".repeat(200));
		let clamped = sanitize_upload_filename(&long_name, "photo.png").unwrap();
		assert!(clamped.len() <= MAX_UPLOAD_FILENAME_BYTES);
		assert!(clamped.ends_with(".png"));

		let noisy_desc = format!("  hello\x00\nworld\x1b {}  ", "é".repeat(600));
		let desc = sanitize_attachment_description(&noisy_desc);
		assert!(!desc.chars().any(char::is_control));
		assert!(desc.len() <= MAX_ATTACHMENT_DESCRIPTION_BYTES);
		assert!(desc.chars().count() <= MAX_ATTACHMENT_DESCRIPTION_CHARS);
		assert!(desc.starts_with("helloworld "));

		assert_eq!(wire_attachment_filename("cat.png", false), "cat.png");
		assert_eq!(wire_attachment_filename("cat.png", true), "SPOILER_cat.png");
		assert_eq!(
			wire_attachment_filename("SPOILER_cat.png", true),
			"SPOILER_cat.png"
		);
	}

	#[test]
	fn attachments_validate_media_placeholder_and_sanitize_original_extension() {
		let mut attachment = Attachment {
			id: Id(1),
			filename: "photo.png".into(),
			description: None,
			content_type: Some("image/png".into()),
			size: 128,
			media: EmbedMedia {
				placeholder: vec![1; crate::MAX_PLACEHOLDER_BYTES],
				..EmbedMedia::default()
			},
			spoiler: false,
			duration_ms: None,
			waveform: Vec::new(),
		};
		assert!(valid_attachments(std::slice::from_ref(&attachment)));
		attachment.media.placeholder.push(1);
		assert!(!valid_attachments(&[attachment]));

		for original in ["file.png\r\n/../../evil", "file.png\r\n", "file.png\\evil"] {
			let sanitized = sanitize_upload_filename("sunset", original)
				.expect("valid user stem should still sanitize");
			assert!(
				!sanitized
					.chars()
					.any(|c| c.is_control() || matches!(c, '/' | '\\' | ':')),
				"{original:?} -> {sanitized:?}"
			);
			assert!(!matches!(sanitized.as_str(), "." | ".."));
		}
	}
}
#[derive(Default)]
pub struct AttachmentList(pub Vec<Attachment>);
impl<'de> Deserialize<'de> for AttachmentList {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		crate::validation::deserialize_bounded_seq::<_, Attachment, MAX_ATTACHMENTS>(
			deserializer,
			"at most ten attachments",
			"attachment limit",
		)
		.map(Self)
	}
}
