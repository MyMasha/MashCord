//! Mobile FFI / JNI core for MashCord Android (`libmashcord_mobile.so`).
//!
//! Exposes MashCord's real-time Dual-AI v3 noise suppressor (`mashcord-noise-suppressor`),
//! 48 kHz Opus VoIP codec, Discord Voice `aead_xchacha20_poly1305_rtpsize` RTP crypto, and
//! UDP IP Discovery to Kotlin/Jetpack Compose with bounded memory and zero telemetry.

pub mod audio;
#[cfg(target_os = "android")]
mod jni_bridge;
pub mod voice_rtp;

pub use audio::{MobileAudioPipeline, pack_telemetry};
pub use voice_rtp::{
	DecryptedRtp, ENCRYPTION_MODE, MAX_REMOTE_DECODERS, MAX_VOICE_PACKET_BYTES, MobileVoiceCrypto,
	MobileVoiceSession, OPUS_FRAME_SAMPLES, build_ip_discovery_packet, parse_ip_discovery_response,
};
