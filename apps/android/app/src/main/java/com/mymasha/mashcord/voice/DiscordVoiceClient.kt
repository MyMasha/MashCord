package com.mymasha.mashcord.voice

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.os.Process
import com.mymasha.mashcord.model.VoiceSettings
import com.mymasha.mashcord.model.VoiceStatus
import com.mymasha.mashcord.nativebridge.AudioTelemetry
import com.mymasha.mashcord.nativebridge.MashCordNative
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONObject
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/**
 * Real-time Discord Voice Gateway v8 + UDP media client for Android.
 *
 * Pipeline:
 * - TX: AudioRecord (48 kHz VOICE_COMMUNICATION) -> Rust MashKrisp Dual-AI v3 + Opus + XChaCha20-Poly1305 AEAD -> UDP
 * - RX: UDP -> Rust AEAD decrypt + bounded 64-peer Opus decode -> AudioTrack (48 kHz)
 */
class DiscordVoiceClient(
    private val serverId: String,
    private val userId: String,
    private val sessionId: String,
    private val voiceToken: String,
    private val endpoint: String,
    initialSettings: VoiceSettings,
    private val scope: CoroutineScope,
    private val onStatus: (VoiceStatus, String?) -> Unit,
    private val onTelemetry: (AudioTelemetry) -> Unit,
) {
    private val wsClient = OkHttpClient.Builder()
        .connectTimeout(12, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.MILLISECONDS)
        .build()

    private val running = AtomicBoolean(true)
    private val settingsRef = AtomicReference(initialSettings)
    private var ws: WebSocket? = null
    private var heartbeatJob: Job? = null
    private var udpSocket: DatagramSocket? = null
    private var txThread: Thread? = null
    private var rxThread: Thread? = null

    @Volatile
    private var ssrc: Int = 0
    @Volatile
    private var remoteAddr: InetAddress? = null
    @Volatile
    private var remotePort: Int = 0
    @Volatile
    private var nativeSessionHandle: Long = 0L
    @Volatile
    private var lastSpeaking: Boolean = false

    fun start() {
        if (!MashCordNative.isLoaded) {
            onStatus(VoiceStatus.ERROR, "Bibliothèque native libmashcord_mobile.so absente.")
            return
        }
        onStatus(VoiceStatus.CONNECTING, null)
        val cleanHost = endpoint.removePrefix("wss://").removePrefix("https://").substringBefore("/")
        val url = "wss://$cleanHost/?v=8"
        ws = wsClient.newWebSocket(Request.Builder().url(url).build(), object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                val d = JSONObject()
                    .put("server_id", serverId)
                    .put("user_id", userId)
                    .put("session_id", sessionId)
                    .put("token", voiceToken)
                    .put("max_dave_protocol_version", 0)
                webSocket.send(JSONObject().put("op", 0).put("d", d).toString())
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                handleVoiceSignal(webSocket, text)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                if (running.get()) {
                    onStatus(VoiceStatus.DISCONNECTED, "Vocal fermé ($code)")
                    stop()
                }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                if (running.get()) {
                    onStatus(VoiceStatus.ERROR, "Connexion vocale perdue.")
                    stop()
                }
            }
        })
    }

    fun updateSettings(next: VoiceSettings) {
        val prev = settingsRef.getAndSet(next)
        val handle = nativeSessionHandle
        if (handle != 0L && (prev.mode != next.mode || prev.attenuationLimitDb != next.attenuationLimitDb)) {
            MashCordNative.nativeConfigureVoiceSession(
                handle,
                next.mode.nativeId,
                next.attenuationLimitDb,
            )
        }
    }

    fun stop() {
        if (!running.compareAndSet(true, false)) return
        heartbeatJob?.cancel()
        runCatching { ws?.close(1000, "Leave voice") }
        ws = null
        runCatching { udpSocket?.close() }
        udpSocket = null
        txThread?.join(400)
        rxThread?.join(400)
        txThread = null
        rxThread = null
        val handle = nativeSessionHandle
        nativeSessionHandle = 0L
        if (handle != 0L) {
            MashCordNative.nativeDestroyVoiceSession(handle)
        }
        onStatus(VoiceStatus.DISCONNECTED, null)
    }

    private fun handleVoiceSignal(webSocket: WebSocket, raw: String) {
        val json = try {
            JSONObject(raw)
        } catch (_: Exception) {
            return
        }
        val d = json.optJSONObject("d")
        when (json.optInt("op", -1)) {
            8 -> { // HELLO
                val interval = d?.optLong("heartbeat_interval", 13750L)
                    ?.coerceIn(3000L, 60000L) ?: 13750L
                heartbeatJob?.cancel()
                heartbeatJob = scope.launch(Dispatchers.IO) {
                    while (isActive && running.get()) {
                        val hb = JSONObject()
                            .put("op", 3)
                            .put("d", JSONObject().put("t", System.currentTimeMillis()).put("seq_ack", -1))
                            .toString()
                        webSocket.send(hb)
                        delay(interval)
                    }
                }
            }

            2 -> { // READY
                if (d == null) return
                ssrc = d.optInt("ssrc", 0)
                val ip = d.optString("ip", "")
                remotePort = d.optInt("port", 0)
                if (ip.isBlank() || remotePort <= 0) {
                    onStatus(VoiceStatus.ERROR, "Endpoint UDP vocal invalide.")
                    return
                }
                scope.launch(Dispatchers.IO) {
                    performUdpDiscoveryAndSelectProtocol(webSocket, ip, remotePort, ssrc)
                }
            }

            4 -> { // SESSION_DESCRIPTION
                if (d == null) return
                val keyArr = d.optJSONArray("secret_key") ?: return
                if (keyArr.length() != 32) {
                    onStatus(VoiceStatus.ERROR, "Clé vocale AEAD invalide.")
                    return
                }
                val key = ByteArray(32) { idx -> (keyArr.getInt(idx) and 0xFF).toByte() }
                val cfg = settingsRef.get()
                val handle = MashCordNative.nativeCreateVoiceSession(
                    ssrc,
                    key,
                    cfg.mode.nativeId,
                    cfg.attenuationLimitDb,
                )
                key.fill(0)
                if (handle == 0L) {
                    onStatus(VoiceStatus.ERROR, "Impossible d'initialiser la session vocale Rust.")
                    return
                }
                nativeSessionHandle = handle
                onStatus(VoiceStatus.CONNECTED, null)
                startMediaThreads(webSocket)
            }
        }
    }

    private fun performUdpDiscoveryAndSelectProtocol(
        webSocket: WebSocket,
        ip: String,
        port: Int,
        localSsrc: Int,
    ) {
        try {
            val addr = InetAddress.getByName(ip)
            remoteAddr = addr
            val sock = DatagramSocket().apply { soTimeout = 4000 }
            udpSocket = sock

            val req = MashCordNative.nativeBuildIpDiscovery(localSsrc)
                ?: throw IllegalStateException("IP discovery build failed")
            sock.send(DatagramPacket(req, req.size, addr, port))

            val respBuf = ByteArray(74)
            val respPkt = DatagramPacket(respBuf, respBuf.size)
            sock.receive(respPkt)
            val ext = MashCordNative.nativeParseIpDiscovery(respBuf)
            val parts = ext.split(":")
            if (parts.size != 2) {
                onStatus(VoiceStatus.ERROR, "Échec de la découverte UDP IP.")
                return
            }
            val extIp = parts[0]
            val extPort = parts[1].toInt()
            sock.soTimeout = 100

            val select = JSONObject()
                .put("op", 1)
                .put(
                    "d",
                    JSONObject()
                        .put("protocol", "udp")
                        .put(
                            "data",
                            JSONObject()
                                .put("address", extIp)
                                .put("port", extPort)
                                .put("mode", "aead_xchacha20_poly1305_rtpsize")
                        )
                )
                .toString()
            webSocket.send(select)
        } catch (e: Exception) {
            if (running.get()) {
                onStatus(VoiceStatus.ERROR, "Découverte UDP vocale échouée : ${e.message}")
            }
        }
    }

    @SuppressLint("MissingPermission")
    private fun startMediaThreads(webSocket: WebSocket) {
        val sock = udpSocket ?: return
        val addr = remoteAddr ?: return
        val port = remotePort

        txThread = Thread({
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            val minRec = AudioRecord.getMinBufferSize(
                SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            ).coerceAtLeast(OPUS_SAMPLES * 4)

            var rec: AudioRecord? = null
            try {
                rec = AudioRecord(
                    MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                    SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    minRec * 2,
                )
                if (rec.state != AudioRecord.STATE_INITIALIZED) return@Thread
                rec.startRecording()

                val pcm960 = ShortArray(OPUS_SAMPLES)
                val packedTel = FloatArray(7)
                var frameCount = 0
                while (running.get()) {
                    val read = rec.read(pcm960, 0, OPUS_SAMPLES, AudioRecord.READ_BLOCKING)
                    if (read != OPUS_SAMPLES) continue
                    val cfg = settingsRef.get()
                    if (cfg.muted || cfg.deafened) {
                        setSpeaking(webSocket, false)
                        continue
                    }
                    val handle = nativeSessionHandle
                    if (handle == 0L) break
                    val sealed = MashCordNative.nativeEncodeVoice20ms(handle, pcm960, packedTel)
                        ?: continue
                    val tel = AudioTelemetry.fromPacked(packedTel)
                    setSpeaking(webSocket, tel.speechActive)
                    runCatching { sock.send(DatagramPacket(sealed, sealed.size, addr, port)) }
                    frameCount++
                    if (frameCount % 2 == 0) onTelemetry(tel)
                }
            } finally {
                runCatching { rec?.stop() }
                runCatching { rec?.release() }
            }
        }, "mashcord-voice-tx").apply { start() }

        rxThread = Thread({
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            val minPlay = AudioTrack.getMinBufferSize(
                SAMPLE_RATE,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            ).coerceAtLeast(OPUS_SAMPLES * 4)

            var track: AudioTrack? = null
            try {
                track = AudioTrack.Builder()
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
                    .setBufferSizeInBytes(minPlay * 2)
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .build()
                track.play()

                val udpBuf = ByteArray(4096)
                val outPcm = ShortArray(OPUS_SAMPLES)
                val pkt = DatagramPacket(udpBuf, udpBuf.size)
                while (running.get()) {
                    try {
                        sock.receive(pkt)
                    } catch (_: Exception) {
                        continue
                    }
                    if (settingsRef.get().deafened) continue
                    val handle = nativeSessionHandle
                    if (handle == 0L) break
                    val len = pkt.length
                    if (len < 32 || len > 4096) continue
                    val decoded = MashCordNative.nativeDecodeVoicePacket(
                        handle,
                        udpBuf.copyOf(len),
                        outPcm,
                    )
                    if (decoded > 0) {
                        track.write(outPcm, 0, decoded, AudioTrack.WRITE_NON_BLOCKING)
                    }
                }
            } finally {
                runCatching { track?.stop() }
                runCatching { track?.release() }
            }
        }, "mashcord-voice-rx").apply { start() }
    }

    private fun setSpeaking(webSocket: WebSocket, speaking: Boolean) {
        if (speaking == lastSpeaking) return
        lastSpeaking = speaking
        val msg = JSONObject()
            .put("op", 5)
            .put(
                "d",
                JSONObject()
                    .put("speaking", if (speaking) 1 else 0)
                    .put("delay", 0)
                    .put("ssrc", ssrc)
            )
            .toString()
        webSocket.send(msg)
    }

    companion object {
        private const val SAMPLE_RATE = 48_000
        private const val OPUS_SAMPLES = 960 // 20 ms @ 48 kHz
    }
}
