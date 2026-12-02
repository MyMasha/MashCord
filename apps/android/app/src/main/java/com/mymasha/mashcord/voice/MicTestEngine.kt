package com.mymasha.mashcord.voice

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.os.Process
import com.mymasha.mashcord.model.VoiceSettings
import com.mymasha.mashcord.nativebridge.AudioTelemetry
import com.mymasha.mashcord.nativebridge.MashCordNative
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.log10
import kotlin.math.sqrt

/**
 * Real-time 48 kHz mono microphone loopback engine running MashCord's native Rust
 * MashKrisp Dual-AI v3 pipeline (`libmashcord_mobile.so`) on a dedicated audio thread.
 */
class MicTestEngine(
    private val onTelemetry: (AudioTelemetry) -> Unit,
    private val onError: (String) -> Unit,
) {
    private val running = AtomicBoolean(false)
    private val pendingSettings = AtomicReference<VoiceSettings?>(null)
    private var workerThread: Thread? = null

    fun start(initialSettings: VoiceSettings) {
        if (!running.compareAndSet(false, true)) return
        pendingSettings.set(initialSettings)
        workerThread = Thread({ runLoop(initialSettings) }, "mashcord-mic-loopback").apply {
            start()
        }
    }

    fun updateSettings(settings: VoiceSettings) {
        pendingSettings.set(settings)
    }

    fun stop() {
        running.set(false)
        workerThread?.join(500)
        workerThread = null
    }

    @SuppressLint("MissingPermission")
    private fun runLoop(initial: VoiceSettings) {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        val minRecBuf = AudioRecord.getMinBufferSize(
            SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        ).coerceAtLeast(FRAME_SAMPLES * 4)

        val minPlayBuf = AudioTrack.getMinBufferSize(
            SAMPLE_RATE,
            AudioFormat.CHANNEL_OUT_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        ).coerceAtLeast(FRAME_SAMPLES * 4)

        var recorder: AudioRecord? = null
        var player: AudioTrack? = null
        var nativeHandle = 0L

        try {
            recorder = AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                minRecBuf * 2,
            )
            if (recorder.state != AudioRecord.STATE_INITIALIZED) {
                onError("Impossible d'ouvrir le microphone Android (48 kHz).")
                return
            }

            player = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build()
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setSampleRate(SAMPLE_RATE)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build()
                )
                .setBufferSizeInBytes(minPlayBuf * 2)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()

            var applied = initial
            if (MashCordNative.isLoaded) {
                nativeHandle = MashCordNative.nativeCreateSuppressor(
                    applied.mode.nativeId,
                    applied.attenuationLimitDb,
                )
            }

            val pcm = ShortArray(FRAME_SAMPLES)
            val packedTelemetry = FloatArray(7)
            var frameCount = 0

            recorder.startRecording()
            player.play()

            while (running.get()) {
                val read = recorder.read(pcm, 0, FRAME_SAMPLES, AudioRecord.READ_BLOCKING)
                if (read != FRAME_SAMPLES) continue

                val next = pendingSettings.getAndSet(null)
                if (next != null && next != applied) {
                    applied = next
                    if (nativeHandle != 0L) {
                        MashCordNative.nativeConfigureSuppressor(
                            nativeHandle,
                            applied.mode.nativeId,
                            applied.attenuationLimitDb,
                        )
                    }
                }

                val telemetry = if (nativeHandle != 0L &&
                    MashCordNative.nativeProcessPcm16Frame(nativeHandle, pcm, packedTelemetry)
                ) {
                    AudioTelemetry.fromPacked(packedTelemetry)
                } else {
                    val db = rmsDb(pcm)
                    AudioTelemetry(
                        inputDb = db,
                        outputDb = db,
                        reductionDb = 0f,
                        speechActive = db > -50f,
                        calibrated = true,
                    )
                }

                player.write(pcm, 0, FRAME_SAMPLES, AudioTrack.WRITE_NON_BLOCKING)
                frameCount++
                if (frameCount % 3 == 0) {
                    onTelemetry(telemetry)
                }
            }
        } catch (e: Exception) {
            onError("Erreur test micro : ${e.message ?: "inconnue"}")
        } finally {
            running.set(false)
            runCatching { recorder?.stop() }
            runCatching { recorder?.release() }
            runCatching { player?.stop() }
            runCatching { player?.release() }
            if (nativeHandle != 0L) {
                MashCordNative.nativeDestroySuppressor(nativeHandle)
            }
        }
    }

    private fun rmsDb(samples: ShortArray): Float {
        var sum = 0.0
        for (s in samples) {
            val f = s / 32768.0
            sum += f * f
        }
        val rms = sqrt(sum / samples.size).coerceAtLeast(1e-5)
        return (20.0 * log10(rms)).toFloat().coerceIn(-100f, 0f)
    }

    companion object {
        private const val SAMPLE_RATE = 48_000
        private const val FRAME_SAMPLES = 480 // 10 ms @ 48 kHz
    }
}
