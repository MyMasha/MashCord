package com.mymasha.mashcord.network

import com.mymasha.mashcord.model.Channel
import com.mymasha.mashcord.model.ChannelKind
import com.mymasha.mashcord.model.ChatMessage
import com.mymasha.mashcord.model.Guild
import com.mymasha.mashcord.model.UserProfile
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
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

sealed interface GatewayEvent {
    data class Ready(
        val user: UserProfile,
        val sessionId: String,
        val guilds: List<Guild>,
        val dmChannels: List<Channel>,
    ) : GatewayEvent

    data class MessageCreated(val message: ChatMessage) : GatewayEvent
    data class MessageDeleted(val channelId: String, val messageId: String) : GatewayEvent
    data class VoiceStateUpdated(
        val userId: String,
        val guildId: String?,
        val channelId: String?,
        val sessionId: String,
    ) : GatewayEvent

    data class VoiceServerUpdated(
        val guildId: String?,
        val channelId: String?,
        val token: String,
        val endpoint: String,
    ) : GatewayEvent

    data class Closed(val reason: String, val recoverable: Boolean) : GatewayEvent
}

/**
 * Bounded Discord Gateway v10 WebSocket client supporting READY, live messages, and Op 4 voice signaling.
 */
class DiscordGatewayClient(
    private val token: String,
    private val scope: CoroutineScope,
    private val onEvent: (GatewayEvent) -> Unit,
) {
    private val client = OkHttpClient.Builder()
        .connectTimeout(12, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.MILLISECONDS)
        .build()

    private var socket: WebSocket? = null
    private var heartbeatJob: Job? = null
    private val sequence = AtomicInteger(-1)
    @Volatile
    private var stopped = false

    fun connect() {
        stopped = false
        val req = Request.Builder().url(GATEWAY_URL).build()
        socket = client.newWebSocket(req, object : WebSocketListener() {
            override fun onMessage(webSocket: WebSocket, text: String) {
                if (text.length > MAX_FRAME_CHARS) {
                    webSocket.close(1009, "Frame too large")
                    return
                }
                handlePayload(webSocket, text)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                heartbeatJob?.cancel()
                val recoverable = code !in setOf(4004, 4010, 4011, 4012, 4013, 4014)
                if (!stopped) {
                    onEvent(GatewayEvent.Closed("Gateway fermé ($code)", recoverable))
                }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                heartbeatJob?.cancel()
                if (!stopped) {
                    onEvent(GatewayEvent.Closed("Connexion Gateway interrompue.", true))
                }
            }
        })
    }

    fun sendVoiceStateUpdate(
        guildId: String?,
        channelId: String?,
        selfMute: Boolean,
        selfDeaf: Boolean,
    ) {
        val d = JSONObject()
            .put("guild_id", guildId ?: JSONObject.NULL)
            .put("channel_id", channelId ?: JSONObject.NULL)
            .put("self_mute", selfMute)
            .put("self_deaf", selfDeaf)
            .put("self_video", false)
        val payload = JSONObject().put("op", 4).put("d", d).toString()
        socket?.send(payload)
    }

    fun close() {
        stopped = true
        heartbeatJob?.cancel()
        socket?.close(1000, "Client shutdown")
        socket = null
    }

    private fun handlePayload(ws: WebSocket, raw: String) {
        val json = try {
            JSONObject(raw)
        } catch (_: Exception) {
            return
        }
        val seq = json.optInt("s", -1)
        if (seq >= 0) sequence.set(seq)

        when (json.optInt("op", -1)) {
            10 -> { // HELLO
                val intervalMs = json.optJSONObject("d")?.optLong("heartbeat_interval", 41250L)
                    ?.coerceIn(5000L, 120000L) ?: 41250L
                startHeartbeat(ws, intervalMs)
                sendIdentify(ws)
            }

            1 -> sendHeartbeat(ws)
            7, 9 -> ws.close(4000, "Reconnect requested")
            0 -> { // DISPATCH
                val type = json.optString("t", "")
                val d = json.optJSONObject("d") ?: return
                handleDispatch(type, d)
            }
        }
    }

    private fun handleDispatch(type: String, d: JSONObject) {
        when (type) {
            "READY" -> {
                val userObj = d.optJSONObject("user") ?: return
                val user = UserProfile(
                    id = userObj.getString("id"),
                    username = userObj.optString("username", "user"),
                    globalName = userObj.optString("global_name", "")
                        .takeIf { it.isNotBlank() && it != "null" },
                )
                val guilds = parseReadyGuilds(d.optJSONArray("guilds"))
                val dms = parseReadyDms(d.optJSONArray("private_channels"))
                onEvent(
                    GatewayEvent.Ready(
                        user = user,
                        sessionId = d.optString("session_id", ""),
                        guilds = guilds,
                        dmChannels = dms,
                    )
                )
            }

            "MESSAGE_CREATE" -> {
                onEvent(GatewayEvent.MessageCreated(DiscordRestClient.parseMessage(d)))
            }

            "MESSAGE_DELETE" -> {
                val channelId = d.optString("channel_id", "")
                val messageId = d.optString("id", "")
                if (channelId.isNotBlank() && messageId.isNotBlank()) {
                    onEvent(GatewayEvent.MessageDeleted(channelId, messageId))
                }
            }

            "VOICE_STATE_UPDATE" -> {
                val userId = d.optString("user_id", "")
                val sessionId = d.optString("session_id", "")
                val guildId = d.optString("guild_id", "").takeIf { it.isNotBlank() && it != "null" }
                val channelId = d.optString("channel_id", "").takeIf { it.isNotBlank() && it != "null" }
                if (userId.isNotBlank()) {
                    onEvent(GatewayEvent.VoiceStateUpdated(userId, guildId, channelId, sessionId))
                }
            }

            "VOICE_SERVER_UPDATE" -> {
                val token = d.optString("token", "")
                val endpoint = d.optString("endpoint", "")
                val guildId = d.optString("guild_id", "").takeIf { it.isNotBlank() && it != "null" }
                val channelId = d.optString("channel_id", "").takeIf { it.isNotBlank() && it != "null" }
                if (token.isNotBlank() && endpoint.isNotBlank()) {
                    onEvent(GatewayEvent.VoiceServerUpdated(guildId, channelId, token, endpoint))
                }
            }
        }
    }

    private fun startHeartbeat(ws: WebSocket, intervalMs: Long) {
        heartbeatJob?.cancel()
        heartbeatJob = scope.launch(Dispatchers.IO) {
            delay((intervalMs * 0.25).toLong().coerceAtLeast(1000L))
            while (isActive && !stopped) {
                sendHeartbeat(ws)
                delay(intervalMs)
            }
        }
    }

    private fun sendHeartbeat(ws: WebSocket) {
        val seq = sequence.get()
        val payload = JSONObject()
            .put("op", 1)
            .put("d", if (seq >= 0) seq else JSONObject.NULL)
            .toString()
        ws.send(payload)
    }

    private fun sendIdentify(ws: WebSocket) {
        val props = JSONObject()
            .put("os", "Android")
            .put("browser", "MashCord Android")
            .put("device", "MashCord Mobile")
        val d = JSONObject()
            .put("token", token)
            .put("capabilities", 16381)
            .put("properties", props)
            .put("compress", false)
        ws.send(JSONObject().put("op", 2).put("d", d).toString())
    }

    private fun parseReadyGuilds(arr: JSONArray?): List<Guild> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until minOf(arr.length(), 200)) {
                val g = arr.getJSONObject(i)
                val gid = g.optString("id", "")
                if (gid.isBlank()) continue
                val props = g.optJSONObject("properties")
                val name = props?.optString("name", "")?.takeIf { it.isNotBlank() }
                    ?: g.optString("name", "Serveur")
                val chArr = g.optJSONArray("channels")
                val channels = buildList {
                    if (chArr != null) {
                        for (cIdx in 0 until minOf(chArr.length(), 300)) {
                            val c = chArr.getJSONObject(cIdx)
                            val kind = when (c.optInt("type", -1)) {
                                0, 5 -> ChannelKind.TEXT
                                2, 13 -> ChannelKind.VOICE
                                else -> continue
                            }
                            add(
                                Channel(
                                    id = c.optString("id", ""),
                                    guildId = gid,
                                    name = c.optString("name", "salon"),
                                    kind = kind,
                                    position = c.optInt("position", cIdx),
                                )
                            )
                        }
                    }
                }.sortedWith(compareBy<Channel> { it.kind.ordinal }.thenBy { it.position })
                add(Guild(id = gid, name = name, channels = channels))
            }
        }
    }

    private fun parseReadyDms(arr: JSONArray?): List<Channel> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until minOf(arr.length(), 200)) {
                val c = arr.getJSONObject(i)
                val id = c.optString("id", "")
                if (id.isBlank()) continue
                val name = c.optString("name", "").takeIf { it.isNotBlank() && it != "null" }
                    ?: run {
                        val recs = c.optJSONArray("recipients")
                        if (recs != null && recs.length() > 0) {
                            (0 until recs.length()).joinToString(", ") { idx ->
                                val r = recs.getJSONObject(idx)
                                r.optString("global_name", "").takeIf { it.isNotBlank() && it != "null" }
                                    ?: r.optString("username", "Ami")
                            }
                        } else {
                            "MP #$id"
                        }
                    }
                add(Channel(id = id, guildId = null, name = name, kind = ChannelKind.DM))
            }
        }
    }

    companion object {
        private const val GATEWAY_URL = "wss://gateway.discord.gg/?v=10&encoding=json"
        private const val MAX_FRAME_CHARS = 8 * 1024 * 1024
    }
}
