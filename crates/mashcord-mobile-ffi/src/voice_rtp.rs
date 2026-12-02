#![forbid(unsafe_code)]

//! Discord Voice UDP transport primitives for Android:
//! - Documented 74-byte UDP IP Discovery packet builder & parser
//! - Documented `aead_xchacha20_poly1305_rtpsize` RTP AEAD transport encryption/decryption
//! - 48 kHz mono Opus encoder + bounded per-SSRC Opus decoder map (max 64 participants)
//! - End-to-end 20 ms voice pipeline combining MashKrisp Dual-AI v3 + Opus + AEAD

use std::collections::HashMap;
use std::net::Ipv4Addr;

use chacha20poly1305::{
	KeyInit, XChaCha20Poly1305, XNonce,
	aead::{Aead, Payload},
};
use mashcord_noise_suppressor::{FRAME_SAMPLES, FrameTelemetry, SuppressorMode};
use opus2::{Application, Channels, Decoder, Encoder};
use zeroize::Zeroize;

use crate::audio::MobileAudioPipeline;

/// Discord Voice transport encryption mode supported by MashCord mobile.
pub const ENCRYPTION_MODE: &str = "aead_xchacha20_poly1305_rtpsize";
/// Maximum UDP voice packet size accepted on the wire (matches `discord-voice`).
pub const MAX_VOICE_PACKET_BYTES: usize = 4096;
/// Maximum encoded Opus frame size for 20 ms @ 48 kHz mono.
const MAX_OPUS_FRAME_BYTES: usize = 1276;
/// Bounded per-SSRC remote decoder cache (matches Discord's 64-participant voice cap).
pub const MAX_REMOTE_DECODERS: usize = 64;
/// 20 ms @ 48 kHz mono PCM frame length (`960` samples).
pub const OPUS_FRAME_SAMPLES: usize = FRAME_SAMPLES * 2;
/// Discord Voice RTP payload type for Opus audio.
const OPUS_PAYLOAD_TYPE: u8 = 120;

/// Builds Discord's documented 74-byte UDP IP Discovery request packet (`type = 0x0001`, `len = 70`).
#[must_use]
pub fn build_ip_discovery_packet(ssrc: u32) -> [u8; 74] {
	let mut packet = [0_u8; 74];
	packet[0..2].copy_from_slice(&1_u16.to_be_bytes());
	packet[2..4].copy_from_slice(&70_u16.to_be_bytes());
	packet[4..8].copy_from_slice(&ssrc.to_be_bytes());
	packet
}

/// Parses Discord's 74-byte UDP IP Discovery response (`type = 0x0002`, `len = 70`), returning
/// `(external_ipv4_string, external_port)` only if the IP is a valid IPv4 address and port > 0.
#[must_use]
pub fn parse_ip_discovery_response(packet: &[u8]) -> Option<(String, u16)> {
	if packet.len() != 74 {
		return None;
	}
	let msg_type = u16::from_be_bytes([packet[0], packet[1]]);
	let msg_len = u16::from_be_bytes([packet[2], packet[3]]);
	if msg_type != 2 || msg_len != 70 {
		return None;
	}
	let ip_field = &packet[8..72];
	let nul = ip_field.iter().position(|&b| b == 0)?;
	if nul == 0 {
		return None;
	}
	let ip_str = std::str::from_utf8(&ip_field[..nul]).ok()?;
	let parsed_ip: Ipv4Addr = ip_str.parse().ok()?;
	let port = u16::from_be_bytes([packet[72], packet[73]]);
	if port == 0 {
		return None;
	}
	Some((parsed_ip.to_string(), port))
}

/// Authenticated RTP transport cipher (`aead_xchacha20_poly1305_rtpsize`).
pub struct MobileVoiceCrypto {
	cipher: XChaCha20Poly1305,
	key_copy: [u8; 32],
	nonce_counter: u32,
	ssrc: u32,
	sequence: u16,
	timestamp: u32,
}

impl Drop for MobileVoiceCrypto {
	fn drop(&mut self) {
		self.key_copy.zeroize();
	}
}

/// One authenticated, decrypted incoming RTP Opus packet.
pub struct DecryptedRtp {
	pub ssrc: u32,
	pub sequence: u16,
	pub timestamp: u32,
	pub opus_payload: Vec<u8>,
}

impl MobileVoiceCrypto {
	/// Initializes AEAD transport encryption with the 32-byte Discord voice session key.
	#[must_use]
	pub fn new(ssrc: u32, key: &[u8; 32]) -> Self {
		Self {
			cipher: XChaCha20Poly1305::new(key.into()),
			key_copy: *key,
			nonce_counter: 0,
			ssrc,
			sequence: 0,
			timestamp: 0,
		}
	}

	/// Seals one Opus payload into an authenticated RTP UDP datagram (`rtpsize` framing).
	pub fn seal_opus(&mut self, opus_frame: &[u8]) -> Result<Vec<u8>, &'static str> {
		if opus_frame.is_empty() || opus_frame.len() > MAX_OPUS_FRAME_BYTES {
			return Err("Opus payload exceeds transport bounds");
		}
		self.nonce_counter = self
			.nonce_counter
			.checked_add(1)
			.ok_or("Voice transport nonce exhausted; rejoin the call")?;

		let mut header = [0_u8; 12];
		header[0] = 0x80; // RTP v2, no padding, no extension, 0 CSRC
		header[1] = OPUS_PAYLOAD_TYPE;
		header[2..4].copy_from_slice(&self.sequence.to_be_bytes());
		header[4..8].copy_from_slice(&self.timestamp.to_be_bytes());
		header[8..12].copy_from_slice(&self.ssrc.to_be_bytes());
		self.sequence = self.sequence.wrapping_add(1);
		self.timestamp = self.timestamp.wrapping_add(OPUS_FRAME_SAMPLES as u32);

		let mut nonce = [0_u8; 24];
		nonce[..4].copy_from_slice(&self.nonce_counter.to_be_bytes());
		let ciphertext = self
			.cipher
			.encrypt(
				XNonce::from_slice(&nonce),
				Payload {
					msg: opus_frame,
					aad: &header,
				},
			)
			.map_err(|_| "Voice RTP encryption failed")?;

		let mut out = Vec::with_capacity(header.len() + ciphertext.len() + 4);
		out.extend_from_slice(&header);
		out.extend_from_slice(&ciphertext);
		out.extend_from_slice(&nonce[..4]);
		Ok(out)
	}

	/// Authenticates and decrypts one incoming `aead_xchacha20_poly1305_rtpsize` Opus RTP packet.
	#[must_use]
	pub fn open_opus(&self, packet: &[u8]) -> Option<DecryptedRtp> {
		if packet.len() < 32 || packet.len() > MAX_VOICE_PACKET_BYTES {
			return None;
		}
		if packet[0] >> 6 != 2 {
			return None;
		}
		let payload_type = packet[1] & 0x7f;
		if payload_type != OPUS_PAYLOAD_TYPE && payload_type != 96 {
			return None;
		}
		let csrc_end = 12 + usize::from(packet[0] & 0x0f) * 4;
		let extended = packet[0] & 0x10 != 0;
		let header_len = csrc_end + if extended { 4 } else { 0 };
		if header_len + 20 > packet.len() {
			return None;
		}

		let mut nonce = [0_u8; 24];
		nonce[..4].copy_from_slice(&packet[packet.len() - 4..]);
		let mut frame = self
			.cipher
			.decrypt(
				XNonce::from_slice(&nonce),
				Payload {
					msg: &packet[header_len..packet.len() - 4],
					aad: &packet[..header_len],
				},
			)
			.ok()?;

		if extended {
			let ext_words = u16::from_be_bytes([packet[csrc_end + 2], packet[csrc_end + 3]]);
			let ext_bytes = usize::from(ext_words) * 4;
			if ext_bytes > frame.len() {
				return None;
			}
			frame.drain(..ext_bytes);
		}
		if packet[0] & 0x20 != 0 {
			let pad = usize::from(*frame.last()?);
			if pad == 0 || pad > frame.len() {
				return None;
			}
			frame.truncate(frame.len() - pad);
		}
		if frame.is_empty() {
			return None;
		}
		Some(DecryptedRtp {
			ssrc: u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]),
			sequence: u16::from_be_bytes([packet[2], packet[3]]),
			timestamp: u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]),
			opus_payload: frame,
		})
	}
}

/// Complete real-time mobile voice media session:
/// MashKrisp Dual-AI v3 denoising → 48 kHz Opus encode → AEAD RTP seal, and
/// AEAD RTP open → bounded per-SSRC Opus decode.
pub struct MobileVoiceSession {
	audio: MobileAudioPipeline,
	crypto: MobileVoiceCrypto,
	encoder: Encoder,
	opus_scratch: [u8; MAX_OPUS_FRAME_BYTES],
	decoders: HashMap<u32, (u64, Decoder)>,
	decode_tick: u64,
}

impl MobileVoiceSession {
	/// Creates a voice session bound to `ssrc` and the 32-byte Discord voice secret key.
	pub fn new(
		ssrc: u32,
		secret_key: &[u8; 32],
		mode: SuppressorMode,
		attenuation_limit_db: f32,
	) -> Result<Self, &'static str> {
		let audio = MobileAudioPipeline::new(mode, attenuation_limit_db)?;
		let mut encoder = Encoder::new(48_000, Channels::Mono, Application::Voip)
			.map_err(|_| "Could not initialize Opus VoIP encoder")?;
		let _ = encoder.set_bitrate(opus2::Bitrate::Bits(64_000));
		let _ = encoder.set_inband_fec(true);
		Ok(Self {
			audio,
			crypto: MobileVoiceCrypto::new(ssrc, secret_key),
			encoder,
			opus_scratch: [0; MAX_OPUS_FRAME_BYTES],
			decoders: HashMap::new(),
			decode_tick: 0,
		})
	}

	/// Live hot-swap of MashKrisp mode and attenuation limit during an active mobile call.
	pub fn configure(
		&mut self,
		mode: SuppressorMode,
		attenuation_limit_db: f32,
	) -> Result<(), &'static str> {
		self.audio.configure(mode, attenuation_limit_db)
	}

	/// Denoises one 20 ms (`960`-sample @ 48 kHz mono) capture frame, Opus-encodes it, and
	/// seals it into an authenticated Discord Voice UDP datagram.
	pub fn encode_and_seal_20ms(
		&mut self,
		pcm960: &mut [i16; OPUS_FRAME_SAMPLES],
	) -> Result<(Vec<u8>, FrameTelemetry), &'static str> {
		let telemetry = self.audio.process_pcm16_20ms(pcm960)?;
		let opus_len = self
			.encoder
			.encode(pcm960, &mut self.opus_scratch)
			.map_err(|_| "Opus encode failed")?;
		let sealed = self.crypto.seal_opus(&self.opus_scratch[..opus_len])?;
		Ok((sealed, telemetry))
	}

	/// Authenticates and decrypts an incoming Discord Voice UDP packet and decodes its Opus
	/// payload into `out_pcm960` (48 kHz mono `i16`). Returns `(sender_ssrc, decoded_samples)`.
	pub fn open_and_decode(
		&mut self,
		udp_packet: &[u8],
		out_pcm960: &mut [i16; OPUS_FRAME_SAMPLES],
	) -> Option<(u32, usize)> {
		let rtp = self.crypto.open_opus(udp_packet)?;
		// Ignore own loopback packets if echoed back.
		if rtp.ssrc == self.crypto.ssrc {
			return None;
		}
		self.decode_tick = self.decode_tick.wrapping_add(1);
		let tick = self.decode_tick;
		if !self.decoders.contains_key(&rtp.ssrc) {
			if self.decoders.len() >= MAX_REMOTE_DECODERS {
				// Evict least-recently-used participant decoder to keep memory strictly bounded.
				if let Some((&oldest_ssrc, _)) = self
					.decoders
					.iter()
					.min_by_key(|(_, (last_used, _))| *last_used)
				{
					self.decoders.remove(&oldest_ssrc);
				}
			}
			let decoder = Decoder::new(48_000, Channels::Mono).ok()?;
			self.decoders.insert(rtp.ssrc, (tick, decoder));
		}
		let entry = self.decoders.get_mut(&rtp.ssrc)?;
		entry.0 = tick;
		let decoded = entry.1.decode(&rtp.opus_payload, out_pcm960, false).ok()?;
		Some((rtp.ssrc, decoded))
	}

	/// Number of currently cached per-SSRC decoders (bounded to [`MAX_REMOTE_DECODERS`]).
	#[must_use]
	pub fn active_decoder_count(&self) -> usize {
		self.decoders.len()
	}
}
