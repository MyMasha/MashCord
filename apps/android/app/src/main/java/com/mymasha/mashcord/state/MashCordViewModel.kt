package com.mymasha.mashcord.state

import android.app.Application
import android.content.Context
import android.media.AudioManager
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.mymasha.mashcord.model.ActiveVoiceCall
import com.mymasha.mashcord.model.Channel
import com.mymasha.mashcord.model.ChannelKind
import com.mymasha.mashcord.model.ChatMessage
import com.mymasha.mashcord.model.Guild
import com.mymasha.mashcord.model.MashCordUiState
import com.mymasha.mashcord.model.NoiseMode
import com.mymasha.mashcord.model.SessionPhase
import com.mymasha.mashcord.model.UserProfile
import com.mymasha.mashcord.model.VoiceStatus
import com.mymasha.mashcord.network.DiscordGatewayClient
import com.mymasha.mashcord.network.DiscordRestClient
import com.mymasha.mashcord.network.GatewayEvent
import com.mymasha.mashcord.security.SecureTokenStore
import com.mymasha.mashcord.voice.DiscordVoiceClient
import com.mymasha.mashcord.voice.MicTestEngine
import com.mymasha.mashcord.voice.VoiceCallService
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

class MashCordViewModel(application: Application) : AndroidViewModel(application) {
    private val tokenStore = SecureTokenStore(application)
    private val audioManager = application.getSystemService(Context.AUDIO_SERVICE) as AudioManager

    private val _uiState = MutableStateFlow(MashCordUiState())
    val uiState: StateFlow<MashCordUiState> = _uiState.asStateFlow()

    private var restClient: DiscordRestClient? = null
    private var gatewayClient: DiscordGatewayClient? = null
    private var voiceClient: DiscordVoiceClient? = null
    private var micTestEngine: MicTestEngine? = null

    private var gatewayVoiceSessionId: String? = null
    private var pendingVoiceChannel: Channel? = null

    init {
        val saved = tokenStore.loadToken()
        if (!saved.isNullOrBlank()) {
            loginWithToken(saved, persist = false)
        }
    }

    fun loginWithToken(rawToken: String, persist: Boolean = true) {
        val token = rawToken.trim().removeSurrounding("\"")
        if (token.isBlank()) {
            _uiState.update { it.copy(errorMessage = "Token vide.") }
            return
        }
        stopMicTest()
        leaveVoiceChannel()
        gatewayClient?.close()

        _uiState.update {
            it.copy(
                phase = SessionPhase.CONNECTING,
                isDemo = false,
                errorMessage = null,
                statusBanner = "Connexion à Discord…",
            )
        }

        val rest = DiscordRestClient(token)
        restClient = rest

        viewModelScope.launch {
            try {
                val user = rest.fetchCurrentUser()
                if (persist) tokenStore.saveToken(token)
                _uiState.update { it.copy(currentUser = user, statusBanner = "Ouverture Gateway…") }
                startGateway(token)
            } catch (e: Exception) {
                _uiState.update {
                    it.copy(
                        phase = SessionPhase.LOGIN,
                        statusBanner = null,
                        errorMessage = e.message ?: "Échec de connexion.",
                    )
                }
            }
        }
    }

    fun enterDemoMode() {
        stopMicTest()
        leaveVoiceChannel()
        gatewayClient?.close()
        restClient = null

        val demoChannels = listOf(
            Channel("demo-gen", "demo-guild", "général", ChannelKind.TEXT, 0),
            Channel("demo-audio", "demo-guild", "test-mashkrisp", ChannelKind.TEXT, 1),
            Channel("demo-voc", "demo-guild", "Studio Vocal IA", ChannelKind.VOICE, 2),
        )
        val demoGuild = Guild("demo-guild", "MashCord Mobile", demoChannels)
        val demoDm = Channel("demo-dm", null, "Masha (Démo)", ChannelKind.DM)
        val demoMessages = mapOf(
            "demo-gen" to listOf(
                ChatMessage(
                    id = "1",
                    channelId = "demo-gen",
                    authorName = "MashCord",
                    authorId = "0",
                    content = "Bienvenue sur MashCord Android (v0.3.0) ! Ouvre les Paramètres Vocaux en haut à droite pour tester MashKrisp Dual-AI v3 en direct sur ton micro.",
                    timestampLabel = "12:00",
                ),
                ChatMessage(
                    id = "2",
                    channelId = "demo-gen",
                    authorName = "MashKrisp Dual-AI v3",
                    authorId = "1",
                    content = "Moteur natif Rust ARM64 actif : DeepFilterNet3 48 kHz + filet de sécurité consonnes RNNoise + passe-haut 75 Hz.",
                    timestampLabel = "12:01",
                ),
            ),
            "demo-audio" to listOf(
                ChatMessage(
                    id = "3",
                    channelId = "demo-audio",
                    authorName = "MashCord",
                    authorId = "0",
                    content = "Tape un message ici ou teste la bascule à chaud Désactivé / Équilibré / Maximum en direct !",
                    timestampLabel = "12:02",
                ),
            ),
            "demo-dm" to listOf(
                ChatMessage(
                    id = "4",
                    channelId = "demo-dm",
                    authorName = "Masha (Démo)",
                    authorId = "2",
                    content = "Mode démo hors-ligne actif : aucune donnée n'est envoyée sur le réseau.",
                    timestampLabel = "12:03",
                ),
            ),
        )

        _uiState.update {
            it.copy(
                phase = SessionPhase.READY,
                isDemo = true,
                statusBanner = "Mode Démo hors-ligne",
                errorMessage = null,
                currentUser = UserProfile("demo-me", "utilisateur", "Démo Mobile"),
                guilds = listOf(demoGuild),
                dmChannels = listOf(demoDm),
                selectedGuildId = "demo-guild",
                selectedChannelId = "demo-gen",
                messagesByChannel = demoMessages,
            )
        }
    }

    fun logout() {
        stopMicTest()
        leaveVoiceChannel()
        gatewayClient?.close()
        gatewayClient = null
        restClient = null
        tokenStore.clearToken()
        _uiState.value = MashCordUiState(phase = SessionPhase.LOGIN)
    }

    fun selectGuild(guildId: String?) {
        _uiState.update { state ->
            val nextChannels = if (guildId == null) {
                state.dmChannels
            } else {
                state.guilds.firstOrNull { it.id == guildId }?.channels.orEmpty()
            }
            val firstText = nextChannels.firstOrNull { it.kind != ChannelKind.VOICE }?.id
            state.copy(selectedGuildId = guildId, selectedChannelId = firstText)
        }
        val state = _uiState.value
        val chId = state.selectedChannelId
        if (!state.isDemo && guildId != null && state.activeChannels.isEmpty()) {
            loadGuildChannels(guildId)
        } else if (chId != null) {
            loadMessagesIfNeeded(chId)
        }
    }

    fun selectChannel(channel: Channel) {
        if (channel.kind == ChannelKind.VOICE) {
            joinVoiceChannel(channel)
            return
        }
        _uiState.update { it.copy(selectedChannelId = channel.id) }
        loadMessagesIfNeeded(channel.id)
    }

    fun sendMessage(content: String) {
        val text = content.trim()
        val channelId = _uiState.value.selectedChannelId ?: return
        if (text.isEmpty()) return

        if (_uiState.value.isDemo) {
            val msg = ChatMessage(
                id = "demo-${System.currentTimeMillis()}",
                channelId = channelId,
                authorName = _uiState.value.currentUser?.displayName ?: "Moi",
                authorId = "demo-me",
                content = text,
                timestampLabel = "maintenant",
            )
            appendMessage(msg)
            return
        }

        val rest = restClient ?: return
        _uiState.update { it.copy(sendingMessage = true, errorMessage = null) }
        viewModelScope.launch {
            try {
                val sent = rest.sendMessage(channelId, text)
                appendMessage(sent)
            } catch (e: Exception) {
                _uiState.update { it.copy(errorMessage = e.message ?: "Impossible d'envoyer le message.") }
            } finally {
                _uiState.update { it.copy(sendingMessage = false) }
            }
        }
    }

    fun setNoiseMode(mode: NoiseMode) {
        _uiState.update { it.copy(voiceSettings = it.voiceSettings.copy(mode = mode)) }
        applyLiveVoiceSettings()
    }

    fun setAttenuationLimit(db: Float) {
        val clamped = db.coerceIn(12f, 100f)
        _uiState.update { it.copy(voiceSettings = it.voiceSettings.copy(attenuationLimitDb = clamped)) }
        applyLiveVoiceSettings()
    }

    fun toggleMute() {
        _uiState.update {
            val nextMuted = !it.voiceSettings.muted
            it.copy(voiceSettings = it.voiceSettings.copy(muted = nextMuted))
        }
        applyLiveVoiceSettings()
    }

    fun toggleDeafen() {
        _uiState.update {
            val nextDeaf = !it.voiceSettings.deafened
            it.copy(
                voiceSettings = it.voiceSettings.copy(
                    deafened = nextDeaf,
                    muted = if (nextDeaf) true else it.voiceSettings.muted,
                )
            )
        }
        applyLiveVoiceSettings()
    }

    fun toggleSpeakerphone() {
        val next = !_uiState.value.voiceSettings.speakerphone
        _uiState.update { it.copy(voiceSettings = it.voiceSettings.copy(speakerphone = next)) }
        @Suppress("DEPRECATION")
        runCatching {
            audioManager.mode = AudioManager.MODE_IN_COMMUNICATION
            audioManager.isSpeakerphoneOn = next
        }
    }

    fun toggleMicTest() {
        if (_uiState.value.micTestRunning) {
            stopMicTest()
        } else {
            startMicTest()
        }
    }

    fun startMicTest() {
        if (_uiState.value.micTestRunning) return
        val engine = MicTestEngine(
            onTelemetry = { tel -> _uiState.update { it.copy(telemetry = tel) } },
            onError = { err ->
                _uiState.update { it.copy(micTestRunning = false, errorMessage = err) }
            },
        )
        micTestEngine = engine
        _uiState.update { it.copy(micTestRunning = true, errorMessage = null) }
        engine.start(_uiState.value.voiceSettings)
    }

    fun stopMicTest() {
        micTestEngine?.stop()
        micTestEngine = null
        _uiState.update { it.copy(micTestRunning = false) }
    }

    fun joinVoiceChannel(channel: Channel) {
        stopMicTest()
        leaveVoiceChannel()

        if (_uiState.value.isDemo) {
            _uiState.update {
                it.copy(
                    activeCall = ActiveVoiceCall(
                        guildId = channel.guildId,
                        channelId = channel.id,
                        channelName = channel.name,
                        status = VoiceStatus.CONNECTED,
                    )
                )
            }
            VoiceCallService.start(
                getApplication(),
                channel.name,
                _uiState.value.voiceSettings.mode.label,
            )
            return
        }

        pendingVoiceChannel = channel
        _uiState.update {
            it.copy(
                activeCall = ActiveVoiceCall(
                    guildId = channel.guildId,
                    channelId = channel.id,
                    channelName = channel.name,
                    status = VoiceStatus.SIGNALING,
                )
            )
        }
        val vs = _uiState.value.voiceSettings
        gatewayClient?.sendVoiceStateUpdate(channel.guildId, channel.id, vs.muted, vs.deafened)
    }

    fun leaveVoiceChannel() {
        val current = _uiState.value.activeCall
        voiceClient?.stop()
        voiceClient = null
        pendingVoiceChannel = null
        if (current != null && !_uiState.value.isDemo) {
            gatewayClient?.sendVoiceStateUpdate(current.guildId, null, false, false)
        }
        VoiceCallService.stop(getApplication())
        _uiState.update { it.copy(activeCall = null) }
    }

    fun clearError() {
        _uiState.update { it.copy(errorMessage = null) }
    }

    private fun startGateway(token: String) {
        val gw = DiscordGatewayClient(token, viewModelScope) { event ->
            handleGatewayEvent(event)
        }
        gatewayClient = gw
        gw.connect()
    }

    private fun handleGatewayEvent(event: GatewayEvent) {
        when (event) {
            is GatewayEvent.Ready -> {
                val firstGuild = event.guilds.firstOrNull()
                val firstText = firstGuild?.channels?.firstOrNull { it.kind != ChannelKind.VOICE }
                    ?: event.dmChannels.firstOrNull()
                _uiState.update {
                    it.copy(
                        phase = SessionPhase.READY,
                        statusBanner = null,
                        errorMessage = null,
                        currentUser = event.user,
                        guilds = event.guilds,
                        dmChannels = event.dmChannels,
                        selectedGuildId = firstGuild?.id,
                        selectedChannelId = firstText?.id,
                    )
                }
                if (firstText != null) {
                    loadMessagesIfNeeded(firstText.id)
                }
            }

            is GatewayEvent.MessageCreated -> appendMessage(event.message)

            is GatewayEvent.MessageDeleted -> {
                _uiState.update { state ->
                    val existing = state.messagesByChannel[event.channelId] ?: return@update state
                    state.copy(
                        messagesByChannel = state.messagesByChannel + (
                            event.channelId to existing.filterNot { it.id == event.messageId }
                        )
                    )
                }
            }

            is GatewayEvent.VoiceStateUpdated -> {
                val me = _uiState.value.currentUser?.id ?: return
                if (event.userId == me) {
                    gatewayVoiceSessionId = event.sessionId
                }
            }

            is GatewayEvent.VoiceServerUpdated -> {
                val call = _uiState.value.activeCall ?: return
                val me = _uiState.value.currentUser?.id ?: return
                val sessId = gatewayVoiceSessionId ?: return
                val serverId = event.guildId ?: event.channelId ?: call.guildId ?: call.channelId

                voiceClient?.stop()
                @Suppress("DEPRECATION")
                runCatching {
                    audioManager.mode = AudioManager.MODE_IN_COMMUNICATION
                    audioManager.isSpeakerphoneOn = _uiState.value.voiceSettings.speakerphone
                }
                VoiceCallService.start(
                    getApplication(),
                    call.channelName,
                    _uiState.value.voiceSettings.mode.label,
                )
                val vc = DiscordVoiceClient(
                    serverId = serverId,
                    userId = me,
                    sessionId = sessId,
                    voiceToken = event.token,
                    endpoint = event.endpoint,
                    initialSettings = _uiState.value.voiceSettings,
                    scope = viewModelScope,
                    onStatus = { status, err ->
                        _uiState.update { s ->
                            s.copy(activeCall = s.activeCall?.copy(status = status, error = err))
                        }
                    },
                    onTelemetry = { tel -> _uiState.update { it.copy(telemetry = tel) } },
                )
                voiceClient = vc
                vc.start()
            }

            is GatewayEvent.Closed -> {
                _uiState.update {
                    it.copy(
                        statusBanner = if (event.recoverable) "Reconnexion…" else null,
                        errorMessage = if (!event.recoverable) event.reason else null,
                    )
                }
            }
        }
    }

    private fun loadGuildChannels(guildId: String) {
        val rest = restClient ?: return
        viewModelScope.launch {
            runCatching { rest.fetchGuildChannels(guildId) }.onSuccess { channels ->
                _uiState.update { state ->
                    val updatedGuilds = state.guilds.map { g ->
                        if (g.id == guildId) g.copy(channels = channels) else g
                    }
                    val firstText = channels.firstOrNull { it.kind != ChannelKind.VOICE }?.id
                    state.copy(
                        guilds = updatedGuilds,
                        selectedChannelId = state.selectedChannelId ?: firstText,
                    )
                }
                _uiState.value.selectedChannelId?.let { loadMessagesIfNeeded(it) }
            }
        }
    }

    private fun loadMessagesIfNeeded(channelId: String) {
        val state = _uiState.value
        if (state.isDemo || state.messagesByChannel.containsKey(channelId)) return
        val rest = restClient ?: return
        _uiState.update { it.copy(loadingMessages = true) }
        viewModelScope.launch {
            try {
                val msgs = rest.fetchMessages(channelId, 50)
                _uiState.update { s ->
                    s.copy(
                        loadingMessages = false,
                        messagesByChannel = s.messagesByChannel + (channelId to msgs),
                    )
                }
            } catch (e: Exception) {
                _uiState.update {
                    it.copy(loadingMessages = false, errorMessage = e.message)
                }
            }
        }
    }

    private fun appendMessage(msg: ChatMessage) {
        _uiState.update { state ->
            val current = state.messagesByChannel[msg.channelId].orEmpty()
            if (current.any { it.id == msg.id }) return@update state
            val bounded = (current + msg).takeLast(MAX_CACHED_MESSAGES_PER_CHANNEL)
            state.copy(messagesByChannel = state.messagesByChannel + (msg.channelId to bounded))
        }
    }

    private fun applyLiveVoiceSettings() {
        val settings = _uiState.value.voiceSettings
        micTestEngine?.updateSettings(settings)
        voiceClient?.updateSettings(settings)
        val call = _uiState.value.activeCall
        if (call != null && !_uiState.value.isDemo) {
            gatewayClient?.sendVoiceStateUpdate(
                call.guildId,
                call.channelId,
                settings.muted,
                settings.deafened,
            )
        }
    }

    override fun onCleared() {
        stopMicTest()
        leaveVoiceChannel()
        gatewayClient?.close()
        super.onCleared()
    }

    companion object {
        private const val MAX_CACHED_MESSAGES_PER_CHANNEL = 200
    }
}
