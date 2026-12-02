package com.mymasha.mashcord.model

import com.mymasha.mashcord.nativebridge.AudioTelemetry
import com.mymasha.mashcord.nativebridge.MashCordNative

data class UserProfile(
    val id: String,
    val username: String,
    val globalName: String?,
) {
    val displayName: String get() = globalName?.takeIf { it.isNotBlank() } ?: username
}

data class Guild(
    val id: String,
    val name: String,
    val channels: List<Channel> = emptyList(),
) {
    val initials: String
        get() = name.split(" ")
            .filter { it.isNotBlank() }
            .take(2)
            .joinToString("") { it.first().uppercase() }
            .ifBlank { "?" }
}

enum class ChannelKind {
    TEXT,
    VOICE,
    DM,
}

data class Channel(
    val id: String,
    val guildId: String?,
    val name: String,
    val kind: ChannelKind,
    val position: Int = 0,
)

data class ChatMessage(
    val id: String,
    val channelId: String,
    val authorName: String,
    val authorId: String,
    val content: String,
    val timestampLabel: String,
    val pending: Boolean = false,
)

enum class NoiseMode(val nativeId: Int, val label: String, val subtitle: String) {
    OFF(MashCordNative.MODE_OFF, "Désactivé", "Audio micro brut sans filtrage"),
    BALANCED(MashCordNative.MODE_BALANCED, "Équilibré (Faible CPU)", "RNNoise + passe-haut 75 Hz (~0.13 ms)"),
    MAXIMUM(MashCordNative.MODE_MAXIMUM, "Maximum (IA Studio)", "MashKrisp Dual-AI v3 (DeepFilterNet3 + RNNoise)"),
}

data class VoiceSettings(
    val mode: NoiseMode = NoiseMode.MAXIMUM,
    val attenuationLimitDb: Float = 40f,
    val muted: Boolean = false,
    val deafened: Boolean = false,
    val speakerphone: Boolean = true,
)

enum class VoiceStatus(val label: String) {
    DISCONNECTED("Déconnecté"),
    SIGNALING("Signalisation…"),
    CONNECTING("Connexion vocale…"),
    CONNECTED("Connecté (Chiffré AEAD)"),
    ERROR("Erreur vocale"),
}

data class ActiveVoiceCall(
    val guildId: String?,
    val channelId: String,
    val channelName: String,
    val status: VoiceStatus = VoiceStatus.SIGNALING,
    val error: String? = null,
)

enum class SessionPhase {
    LOGIN,
    CONNECTING,
    READY,
}

data class MashCordUiState(
    val phase: SessionPhase = SessionPhase.LOGIN,
    val isDemo: Boolean = false,
    val statusBanner: String? = null,
    val errorMessage: String? = null,
    val currentUser: UserProfile? = null,
    val dmChannels: List<Channel> = emptyList(),
    val guilds: List<Guild> = emptyList(),
    val selectedGuildId: String? = null, // null = Messages Privés (DMs)
    val selectedChannelId: String? = null,
    val messagesByChannel: Map<String, List<ChatMessage>> = emptyMap(),
    val loadingMessages: Boolean = false,
    val sendingMessage: Boolean = false,
    val voiceSettings: VoiceSettings = VoiceSettings(),
    val activeCall: ActiveVoiceCall? = null,
    val micTestRunning: Boolean = false,
    val telemetry: AudioTelemetry = AudioTelemetry(),
    val nativeLoaded: Boolean = MashCordNative.isLoaded,
) {
    val activeChannels: List<Channel>
        get() = if (selectedGuildId == null) {
            dmChannels
        } else {
            guilds.firstOrNull { it.id == selectedGuildId }?.channels.orEmpty()
        }

    val selectedChannel: Channel?
        get() = activeChannels.firstOrNull { it.id == selectedChannelId }
            ?: dmChannels.firstOrNull { it.id == selectedChannelId }

    val activeMessages: List<ChatMessage>
        get() = selectedChannelId?.let { messagesByChannel[it] }.orEmpty()
}
