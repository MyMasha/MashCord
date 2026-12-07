//! Android JNI boundary for `com.mymasha.mashcord.nativebridge.MashCordNative`.
//!
//! All DSP, Opus, and AEAD cryptography stays in safe Rust (`audio.rs`, `voice_rtp.rs`);
//! this module only handles opaque pointer lifecycle and fixed-size JNI array marshalling.

#![allow(unsafe_code)]

use std::sync::Mutex;

use jni::{
	JNIEnv,
	objects::{JByteArray, JClass, JFloatArray, JShortArray},
	sys::{JNI_FALSE, JNI_TRUE, jboolean, jbyteArray, jfloat, jint, jlong, jstring},
};
use mashcord_noise_suppressor::FRAME_SAMPLES;

use crate::{
	audio::{MobileAudioPipeline, pack_telemetry},
	voice_rtp::{
		MAX_VOICE_PACKET_BYTES, MobileVoiceSession, OPUS_FRAME_SAMPLES, build_ip_discovery_packet,
		parse_ip_discovery_response,
	},
};

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeCreateSuppressor(
	_env: JNIEnv<'_>,
	_class: JClass<'_>,
	mode: jint,
	attenuation_limit_db: jfloat,
) -> jlong {
	let mode = MobileAudioPipeline::mode_from_i32(mode);
	match MobileAudioPipeline::new(mode, attenuation_limit_db) {
		Ok(pipeline) => Box::into_raw(Box::new(Mutex::new(pipeline))) as jlong,
		Err(_) => 0,
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeConfigureSuppressor(
	_env: JNIEnv<'_>,
	_class: JClass<'_>,
	handle: jlong,
	mode: jint,
	attenuation_limit_db: jfloat,
) -> jboolean {
	if handle == 0 {
		return JNI_FALSE;
	}
	// SAFETY: `handle` was allocated by `nativeCreateSuppressor` and remains valid until destroy.
	let mutex = unsafe { &*(handle as *const Mutex<MobileAudioPipeline>) };
	let Ok(mut pipeline) = mutex.lock() else {
		return JNI_FALSE;
	};
	let mode = MobileAudioPipeline::mode_from_i32(mode);
	if pipeline.configure(mode, attenuation_limit_db).is_ok() {
		JNI_TRUE
	} else {
		JNI_FALSE
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeProcessPcm16Frame(
	env: JNIEnv<'_>,
	_class: JClass<'_>,
	handle: jlong,
	pcm480: JShortArray<'_>,
	telemetry_out: JFloatArray<'_>,
) -> jboolean {
	if handle == 0 {
		return JNI_FALSE;
	}
	if !env
		.get_array_length(&pcm480)
		.is_ok_and(|len| len >= FRAME_SAMPLES as jint)
	{
		return JNI_FALSE;
	}
	let mut frame = [0_i16; FRAME_SAMPLES];
	if env.get_short_array_region(&pcm480, 0, &mut frame).is_err() {
		return JNI_FALSE;
	}
	// SAFETY: `handle` was allocated by `nativeCreateSuppressor` and remains valid until destroy.
	let mutex = unsafe { &*(handle as *const Mutex<MobileAudioPipeline>) };
	let Ok(mut pipeline) = mutex.lock() else {
		return JNI_FALSE;
	};
	let Ok(telemetry) = pipeline.process_pcm16_frame(&mut frame) else {
		return JNI_FALSE;
	};
	drop(pipeline);
	if env.set_short_array_region(&pcm480, 0, &frame).is_err() {
		return JNI_FALSE;
	}
	if env
		.get_array_length(&telemetry_out)
		.is_ok_and(|len| len >= 7)
	{
		let mut packed = [0.0_f32; 7];
		pack_telemetry(telemetry, &mut packed);
		let _ = env.set_float_array_region(&telemetry_out, 0, &packed);
	}
	JNI_TRUE
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeDestroySuppressor(
	_env: JNIEnv<'_>,
	_class: JClass<'_>,
	handle: jlong,
) {
	if handle != 0 {
		// SAFETY: Reclaims the pointer allocated by `nativeCreateSuppressor` exactly once after worker threads stop.
		unsafe {
			drop(Box::from_raw(handle as *mut Mutex<MobileAudioPipeline>));
		}
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeCreateVoiceSession(
	env: JNIEnv<'_>,
	_class: JClass<'_>,
	ssrc: jint,
	secret_key: JByteArray<'_>,
	mode: jint,
	attenuation_limit_db: jfloat,
) -> jlong {
	let Ok(len) = env.get_array_length(&secret_key) else {
		return 0;
	};
	if len != 32 {
		return 0;
	}
	let Ok(key_vec) = env.convert_byte_array(&secret_key) else {
		return 0;
	};
	let key_vec = zeroize::Zeroizing::new(key_vec);
	let mut key_arr = zeroize::Zeroizing::new([0_u8; 32]);
	if key_vec.len() != 32 {
		return 0;
	}
	key_arr.copy_from_slice(&key_vec);
	let mode = MobileAudioPipeline::mode_from_i32(mode);
	match MobileVoiceSession::new(ssrc as u32, &key_arr, mode, attenuation_limit_db) {
		Ok(session) => Box::into_raw(Box::new(Mutex::new(session))) as jlong,
		Err(_) => 0,
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeConfigureVoiceSession(
	_env: JNIEnv<'_>,
	_class: JClass<'_>,
	handle: jlong,
	mode: jint,
	attenuation_limit_db: jfloat,
) -> jboolean {
	if handle == 0 {
		return JNI_FALSE;
	}
	// SAFETY: `handle` was created by `nativeCreateVoiceSession` and remains valid until destroy.
	let mutex = unsafe { &*(handle as *const Mutex<MobileVoiceSession>) };
	let Ok(mut session) = mutex.lock() else {
		return JNI_FALSE;
	};
	let mode = MobileAudioPipeline::mode_from_i32(mode);
	if session.configure(mode, attenuation_limit_db).is_ok() {
		JNI_TRUE
	} else {
		JNI_FALSE
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeEncodeVoice20ms(
	env: JNIEnv<'_>,
	_class: JClass<'_>,
	handle: jlong,
	pcm960: JShortArray<'_>,
	telemetry_out: JFloatArray<'_>,
) -> jbyteArray {
	if handle == 0 {
		return std::ptr::null_mut();
	}
	if !env
		.get_array_length(&pcm960)
		.is_ok_and(|len| len >= OPUS_FRAME_SAMPLES as jint)
	{
		return std::ptr::null_mut();
	}
	let mut frame = [0_i16; OPUS_FRAME_SAMPLES];
	if env.get_short_array_region(&pcm960, 0, &mut frame).is_err() {
		return std::ptr::null_mut();
	}
	// SAFETY: `handle` was created by `nativeCreateVoiceSession` and remains valid until destroy.
	let mutex = unsafe { &*(handle as *const Mutex<MobileVoiceSession>) };
	let Ok(mut session) = mutex.lock() else {
		return std::ptr::null_mut();
	};
	let Ok((packet, telemetry)) = session.encode_and_seal_20ms(&mut frame) else {
		return std::ptr::null_mut();
	};
	drop(session);
	if env
		.get_array_length(&telemetry_out)
		.is_ok_and(|len| len >= 7)
	{
		let mut packed = [0.0_f32; 7];
		pack_telemetry(telemetry, &mut packed);
		let _ = env.set_float_array_region(&telemetry_out, 0, &packed);
	}
	match env.byte_array_from_slice(&packet) {
		Ok(arr) => arr.into_raw(),
		Err(_) => std::ptr::null_mut(),
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeDecodeVoicePacket(
	env: JNIEnv<'_>,
	_class: JClass<'_>,
	handle: jlong,
	udp_packet: JByteArray<'_>,
	out_pcm960: JShortArray<'_>,
) -> jint {
	if handle == 0 {
		return -1;
	}
	let Ok(len) = env.get_array_length(&udp_packet) else {
		return -1;
	};
	if len <= 0 || len as usize > MAX_VOICE_PACKET_BYTES {
		return -1;
	}
	let Ok(packet) = env.convert_byte_array(&udp_packet) else {
		return -1;
	};
	if packet.len() > MAX_VOICE_PACKET_BYTES {
		return -1;
	}
	// SAFETY: `handle` was created by `nativeCreateVoiceSession` and remains valid until destroy.
	let mutex = unsafe { &*(handle as *const Mutex<MobileVoiceSession>) };
	let Ok(mut session) = mutex.lock() else {
		return -1;
	};
	let mut pcm = [0_i16; OPUS_FRAME_SAMPLES];
	let Some((_ssrc, decoded)) = session.open_and_decode(&packet, &mut pcm) else {
		return 0;
	};
	drop(session);
	let to_copy = decoded.min(OPUS_FRAME_SAMPLES);
	if !env
		.get_array_length(&out_pcm960)
		.is_ok_and(|len| len >= to_copy as jint)
	{
		return -1;
	}
	if env
		.set_short_array_region(&out_pcm960, 0, &pcm[..to_copy])
		.is_err()
	{
		return -1;
	}
	to_copy as jint
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeBuildIpDiscovery(
	env: JNIEnv<'_>,
	_class: JClass<'_>,
	ssrc: jint,
) -> jbyteArray {
	let packet = build_ip_discovery_packet(ssrc as u32);
	match env.byte_array_from_slice(&packet) {
		Ok(arr) => arr.into_raw(),
		Err(_) => std::ptr::null_mut(),
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeParseIpDiscovery(
	env: JNIEnv<'_>,
	_class: JClass<'_>,
	packet: JByteArray<'_>,
) -> jstring {
	let result = env
		.get_array_length(&packet)
		.ok()
		.filter(|&len| len == 74)
		.and_then(|_| env.convert_byte_array(&packet).ok())
		.and_then(|bytes| parse_ip_discovery_response(&bytes))
		.map(|(ip, port)| format!("{ip}:{port}"))
		.unwrap_or_default();
	match env.new_string(result) {
		Ok(s) => s.into_raw(),
		Err(_) => std::ptr::null_mut(),
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mymasha_mashcord_nativebridge_MashCordNative_nativeDestroyVoiceSession(
	_env: JNIEnv<'_>,
	_class: JClass<'_>,
	handle: jlong,
) {
	if handle != 0 {
		// SAFETY: Reclaims the pointer allocated by `nativeCreateVoiceSession` exactly once after TX/RX threads stop.
		unsafe {
			drop(Box::from_raw(handle as *mut Mutex<MobileVoiceSession>));
		}
	}
}
