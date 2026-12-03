package com.mymasha.mashcord.nativebridge

/**
 * Per-frame telemetry emitted by MashCord's native Rust Dual-AI v3 audio engine.
 */
data class AudioTelemetry(
    val inputDb: Float = -100f,
    val outputDb: Float = -100f,
    val reductionDb: Float = 0f,
    val noiseFloorDb: Float = -60f,
    val lsnrDb: Float = -15f,
    val speechActive: Boolean = false,
    val calibrated: Boolean = false,
) {
    companion object {
        fun fromPacked(arr: FloatArray): AudioTelemetry =
            if (arr.size >= 7) {
                AudioTelemetry(
                    inputDb = arr[0],
                    outputDb = arr[1],
                    reductionDb = arr[2],
                    noiseFloorDb = arr[3],
                    lsnrDb = arr[4],
                    speechActive = arr[5] > 0.5f,
                    calibrated = arr[6] > 0.5f,
                )
            } else {
                AudioTelemetry()
            }
    }
}

/**
 * JNI bridge to `libmashcord_mobile.so` (`crates/mashcord-mobile-ffi`).
 *
 * Exposes:
 * - MashKrisp Dual-AI v3 (DeepFilterNet3 48 kHz + phase-aligned RNNoise consonant safeguard)
 * - 48 kHz Opus VoIP codec + Discord Voice `aead_xchacha20_poly1305_rtpsize` RTP crypto
 * - Discord Voice UDP IP Discovery framing
 */
object MashCordNative {
    const val MODE_OFF = 0
    const val MODE_BALANCED = 1
    const val MODE_MAXIMUM = 2

    val isLoaded: Boolean = try {
        System.loadLibrary("mashcord_mobile")
        true
    } catch (_: UnsatisfiedLinkError) {
        false
    }

    external fun nativeCreateSuppressor(mode: Int, attenuationLimitDb: Float): Long
    external fun nativeConfigureSuppressor(handle: Long, mode: Int, attenuationLimitDb: Float): Boolean
    external fun nativeProcessPcm16Frame(handle: Long, pcm480: ShortArray, telemetryOut: FloatArray): Boolean
    external fun nativeDestroySuppressor(handle: Long)

    external fun nativeCreateVoiceSession(
        ssrc: Int,
        secretKey32: ByteArray,
        mode: Int,
        attenuationLimitDb: Float,
    ): Long

    external fun nativeConfigureVoiceSession(handle: Long, mode: Int, attenuationLimitDb: Float): Boolean
    external fun nativeEncodeVoice20ms(
        handle: Long,
        pcm960: ShortArray,
        telemetryOut: FloatArray,
    ): ByteArray?

    external fun nativeDecodeVoicePacket(
        handle: Long,
        udpPacket: ByteArray,
        outPcm960: ShortArray,
    ): Int

    external fun nativeBuildIpDiscovery(ssrc: Int): ByteArray?
    external fun nativeParseIpDiscovery(packet: ByteArray): String
    external fun nativeDestroyVoiceSession(handle: Long)
}
