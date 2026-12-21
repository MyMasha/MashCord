//! High-signal protocol, crypto, bounds, and DSP tests for mashcord-mobile-ffi.

use mashcord_mobile::{
	MAX_REMOTE_DECODERS, MAX_VOICE_PACKET_BYTES, MobileAudioPipeline, MobileVoiceCrypto,
	MobileVoiceSession, OPUS_FRAME_SAMPLES, build_ip_discovery_packet, pack_telemetry,
	parse_ip_discovery_response,
};
use mashcord_noise_suppressor::{FRAME_SAMPLES, SuppressorMode};

#[test]
fn udp_ip_discovery_round_trip_and_rejects_malformed_inputs() {
	let req = build_ip_discovery_packet(0x1234_5678);
	assert_eq!(req.len(), 74);
	assert_eq!(&req[0..2], &1_u16.to_be_bytes());
	assert_eq!(&req[2..4], &70_u16.to_be_bytes());
	assert_eq!(&req[4..8], &0x1234_5678_u32.to_be_bytes());
	// Request packet (type 1) must not parse as a response (type 2).
	assert_eq!(parse_ip_discovery_response(&req), None);

	// Valid response packet.
	let mut resp = [0_u8; 74];
	resp[0..2].copy_from_slice(&2_u16.to_be_bytes());
	resp[2..4].copy_from_slice(&70_u16.to_be_bytes());
	resp[4..8].copy_from_slice(&0x1234_5678_u32.to_be_bytes());
	resp[8..19].copy_from_slice(b"203.0.113.9");
	resp[72..74].copy_from_slice(&51234_u16.to_be_bytes());
	assert_eq!(
		parse_ip_discovery_response(&resp),
		Some(("203.0.113.9".to_owned(), 51234))
	);

	// Port 0 rejected.
	let mut zero_port = resp;
	zero_port[72..74].copy_from_slice(&0_u16.to_be_bytes());
	assert_eq!(parse_ip_discovery_response(&zero_port), None);

	// Non-IPv4 address rejected.
	let mut bad_ip = resp;
	bad_ip[8..24].copy_from_slice(b"not-an-ip-addr\0\0");
	assert_eq!(parse_ip_discovery_response(&bad_ip), None);

	// Truncated packet rejected.
	assert_eq!(parse_ip_discovery_response(&resp[..73]), None);
}

#[test]
fn aead_xchacha20_poly1305_rtpsize_round_trip_and_tamper_rejection() {
	let key = [0xA5_u8; 32];
	let mut sender = MobileVoiceCrypto::new(0x0042_1337, &key);
	let receiver = MobileVoiceCrypto::new(0x0099_0001, &key);

	let opus = [0xF8_u8, 0xFF, 0xFE, 0x11, 0x22, 0x33, 0x44, 0x55];
	let sealed = sender.seal_opus(&opus).expect("seal opus");
	let opened = receiver.open_opus(&sealed).expect("open valid packet");
	assert_eq!(opened.ssrc, 0x0042_1337);
	assert_eq!(opened.sequence, 0);
	assert_eq!(opened.timestamp, 0);
	assert_eq!(opened.opus_payload, opus);

	// Tampered RTP header (AAD) must fail authentication.
	let mut bad_header = sealed.clone();
	bad_header[3] ^= 0x01;
	assert!(receiver.open_opus(&bad_header).is_none());

	// Tampered ciphertext must fail authentication.
	let mut bad_body = sealed.clone();
	bad_body[14] ^= 0x80;
	assert!(receiver.open_opus(&bad_body).is_none());

	// Wrong key must fail authentication.
	let wrong_key = MobileVoiceCrypto::new(1, &[0x5A_u8; 32]);
	assert!(wrong_key.open_opus(&sealed).is_none());

	// Oversized and truncated packets must be rejected.
	assert!(
		receiver
			.open_opus(&[0_u8; MAX_VOICE_PACKET_BYTES + 1])
			.is_none()
	);
	assert!(receiver.open_opus(&sealed[..20]).is_none());
}

#[test]
fn voice_session_end_to_end_denoises_encodes_seals_opens_decodes_and_bounds_decoders() {
	let key = [0x3C_u8; 32];
	let mut alice = MobileVoiceSession::new(1001, &key, SuppressorMode::Maximum, 40.0)
		.expect("alice voice session");
	let mut bob = MobileVoiceSession::new(2002, &key, SuppressorMode::Balanced, 40.0)
		.expect("bob voice session");

	// Generate 20 ms of 440 Hz tone, run Alice encode+seal -> Bob open+decode.
	let mut pcm_in: [i16; OPUS_FRAME_SAMPLES] = std::array::from_fn(|i| {
		let t = i as f32 / 48_000.0;
		(0.35 * (std::f32::consts::TAU * 440.0 * t).sin() * 32767.0) as i16
	});
	let (packet, telemetry) = alice
		.encode_and_seal_20ms(&mut pcm_in)
		.expect("encode & seal");
	let mut packed = [0.0_f32; 7];
	pack_telemetry(telemetry, &mut packed);
	assert!(packed.iter().all(|v| v.is_finite()));

	// Alice must ignore her own echoed SSRC.
	let mut echo_out = [0_i16; OPUS_FRAME_SAMPLES];
	assert!(alice.open_and_decode(&packet, &mut echo_out).is_none());

	// Bob must authenticate, decrypt, and decode 960 PCM samples.
	let mut decoded_out = [0_i16; OPUS_FRAME_SAMPLES];
	let (sender_ssrc, samples) = bob
		.open_and_decode(&packet, &mut decoded_out)
		.expect("bob decodes alice packet");
	assert_eq!(sender_ssrc, 1001);
	assert_eq!(samples, OPUS_FRAME_SAMPLES);

	// Verify per-SSRC decoder map stays strictly bounded to MAX_REMOTE_DECODERS (64).
	for peer_ssrc in 3000..(3000 + MAX_REMOTE_DECODERS as u32 + 12) {
		let mut peer = MobileVoiceCrypto::new(peer_ssrc, &key);
		// Standard Opus 3-byte comfort silence frame (0xF8, 0xFF, 0xFE).
		let pkt = peer.seal_opus(&[0xF8, 0xFF, 0xFE]).expect("seal silence");
		let _ = bob.open_and_decode(&pkt, &mut decoded_out);
	}
	assert_eq!(bob.active_decoder_count(), MAX_REMOTE_DECODERS);
}

#[test]
fn mobile_audio_pipeline_hotswaps_all_tiers_cleanly() {
	assert_eq!(MobileAudioPipeline::mode_from_i32(0), SuppressorMode::Off);
	assert_eq!(
		MobileAudioPipeline::mode_from_i32(1),
		SuppressorMode::Balanced
	);
	assert_eq!(
		MobileAudioPipeline::mode_from_i32(2),
		SuppressorMode::Maximum
	);
	assert_eq!(
		MobileAudioPipeline::mode_from_i32(3),
		SuppressorMode::Studio
	);

	let mut pipe = MobileAudioPipeline::new(SuppressorMode::Off, 100.0).expect("init off");
	let mut frame = [0_i16; FRAME_SAMPLES];
	for (i, slot) in frame.iter_mut().enumerate() {
		*slot = (((i * 37) % 1000) as i16 - 500) * 4;
	}
	for mode in [
		SuppressorMode::Off,
		SuppressorMode::Balanced,
		SuppressorMode::Maximum,
		SuppressorMode::Studio,
		SuppressorMode::Balanced,
		SuppressorMode::Off,
	] {
		pipe.configure(mode, 100.0).expect("configure mode");
		let mut copy = frame;
		let t = pipe.process_pcm16_frame(&mut copy).expect("process frame");
		assert!(t.input_db.is_finite() && t.output_db.is_finite());
	}
}
