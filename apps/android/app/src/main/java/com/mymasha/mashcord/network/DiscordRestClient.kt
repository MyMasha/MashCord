package com.mymasha.mashcord.network

import com.mymasha.mashcord.model.Channel
import com.mymasha.mashcord.model.ChannelKind
import com.mymasha.mashcord.model.ChatMessage
import com.mymasha.mashcord.model.Guild
import com.mymasha.mashcord.model.UserProfile
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.util.concurrent.TimeUnit

/**
 * Origin-fixed, bounded Discord REST API v10 client (HTTPS-only, no redirects, 2 MiB body cap).
 */
class DiscordRestClient(private val token: String) {
    private val client = OkHttpClient.Builder()
        .connectTimeout(12, TimeUnit.SECONDS)
        .readTimeout(20, TimeUnit.SECONDS)
        .writeTimeout(20, TimeUnit.SECONDS)
        .followRedirects(false)
        .followSslRedirects(false)
        .build()

    suspend fun fetchCurrentUser(): UserProfile = withContext(Dispatchers.IO) {
        val json = JSONObject(get("/users/@me"))
        UserProfile(
            id = json.getString("id"),
            username = json.optString("username", "user"),
            globalName = json.optString("global_name", "").takeIf { it.isNotBlank() && it != "null" },
        )
    }

    suspend fun fetchGuilds(): List<Guild> = withContext(Dispatchers.IO) {
        val arr = JSONArray(get("/users/@me/guilds"))
        buildList {
            for (i in 0 until minOf(arr.length(), MAX_GUILDS)) {
                val obj = arr.getJSONObject(i)
                add(Guild(id = obj.getString("id"), name = obj.optString("name", "Serveur")))
            }
        }
    }

    suspend fun fetchGuildChannels(guildId: String): List<Channel> = withContext(Dispatchers.IO) {
        val arr = JSONArray(get("/guilds/$guildId/channels"))
        buildList {
            for (i in 0 until minOf(arr.length(), MAX_CHANNELS)) {
                val obj = arr.getJSONObject(i)
                val kind = when (obj.optInt("type", -1)) {
                    0, 5 -> ChannelKind.TEXT
                    2, 13 -> ChannelKind.VOICE
                    else -> continue
                }
                add(
                    Channel(
                        id = obj.getString("id"),
                        guildId = guildId,
                        name = obj.optString("name", "salon"),
                        kind = kind,
                        position = obj.optInt("position", i),
                    )
                )
            }
        }.sortedWith(compareBy<Channel> { it.kind.ordinal }.thenBy { it.position })
    }

    suspend fun fetchDmChannels(): List<Channel> = withContext(Dispatchers.IO) {
        val arr = JSONArray(get("/users/@me/channels"))
        buildList {
            for (i in 0 until minOf(arr.length(), MAX_CHANNELS)) {
                val obj = arr.getJSONObject(i)
                val name = obj.optString("name", "").takeIf { it.isNotBlank() && it != "null" }
                    ?: run {
                        val recipients = obj.optJSONArray("recipients")
                        if (recipients != null && recipients.length() > 0) {
                            (0 until recipients.length()).joinToString(", ") { idx ->
                                val r = recipients.getJSONObject(idx)
                                r.optString("global_name", "").takeIf { it.isNotBlank() && it != "null" }
                                    ?: r.optString("username", "Ami")
                            }
                        } else {
                            "Message privé"
                        }
                    }
                add(Channel(id = obj.getString("id"), guildId = null, name = name, kind = ChannelKind.DM))
            }
        }
    }

    suspend fun fetchMessages(channelId: String, limit: Int = 50): List<ChatMessage> =
        withContext(Dispatchers.IO) {
            val clamped = limit.coerceIn(1, 50)
            val arr = JSONArray(get("/channels/$channelId/messages?limit=$clamped"))
            buildList {
                for (i in arr.length() - 1 downTo 0) {
                    add(parseMessage(arr.getJSONObject(i)))
                }
            }
        }

    suspend fun sendMessage(channelId: String, content: String): ChatMessage =
        withContext(Dispatchers.IO) {
            val trimmed = content.trim().take(2000)
            val payload = JSONObject().put("content", trimmed).toString()
            val body = post("/channels/$channelId/messages", payload)
            parseMessage(JSONObject(body))
        }

    private fun get(path: String): String {
        val req = Request.Builder()
            .url(API_ORIGIN + path)
            .header("Authorization", token)
            .header("User-Agent", USER_AGENT)
            .get()
            .build()
        return executeBounded(req)
    }

    private fun post(path: String, jsonBody: String): String {
        val req = Request.Builder()
            .url(API_ORIGIN + path)
            .header("Authorization", token)
            .header("User-Agent", USER_AGENT)
            .post(jsonBody.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return executeBounded(req)
    }

    private fun executeBounded(request: Request): String {
        client.newCall(request).execute().use { resp ->
            if (!resp.isSuccessful) {
                throw IOException(
                    when (resp.code) {
                        401 -> "Session expirée ou token invalide (401)."
                        403 -> "Accès refusé par Discord (403)."
                        429 -> "Limite de requêtes Discord atteinte (429)."
                        else -> "Erreur API Discord (HTTP ${resp.code})."
                    }
                )
            }
            val source = resp.body?.source() ?: throw IOException("Réponse vide.")
            if (source.request(MAX_BODY_BYTES + 1L)) {
                throw IOException("Réponse API trop volumineuse (> 2 Mio).")
            }
            return source.buffer.readUtf8()
        }
    }

    companion object {
        private const val API_ORIGIN = "https://discord.com/api/v10"
        private const val USER_AGENT =
            "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36"
        private const val MAX_BODY_BYTES = 2 * 1024 * 1024
        private const val MAX_GUILDS = 200
        private const val MAX_CHANNELS = 300
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()

        fun parseMessage(obj: JSONObject): ChatMessage {
            val author = obj.optJSONObject("author")
            val authorName = author?.optString("global_name", "")
                ?.takeIf { it.isNotBlank() && it != "null" }
                ?: author?.optString("username", "Utilisateur")
                ?: "Utilisateur"
            val ts = obj.optString("timestamp", "")
            val hhmm = if (ts.length >= 16) ts.substring(11, 16) else ""
            val rawContent = obj.optString("content", "")
            val attachments = obj.optJSONArray("attachments")
            val content = if (rawContent.isNotBlank()) {
                rawContent
            } else if (attachments != null && attachments.length() > 0) {
                "[Pièce jointe : ${attachments.getJSONObject(0).optString("filename", "fichier")}]"
            } else {
                ""
            }
            return ChatMessage(
                id = obj.optString("id", ""),
                channelId = obj.optString("channel_id", ""),
                authorName = authorName,
                authorId = author?.optString("id", "") ?: "",
                content = content,
                timestampLabel = hhmm,
            )
        }
    }
}
