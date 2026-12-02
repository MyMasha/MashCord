package com.mymasha.mashcord

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.lifecycle.viewmodel.compose.viewModel
import com.mymasha.mashcord.model.Channel
import com.mymasha.mashcord.model.ChannelKind
import com.mymasha.mashcord.model.SessionPhase
import com.mymasha.mashcord.state.MashCordViewModel
import com.mymasha.mashcord.ui.ChatScreen
import com.mymasha.mashcord.ui.LoginScreen
import com.mymasha.mashcord.ui.MashCordTheme
import com.mymasha.mashcord.ui.VoiceSettingsSheet

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()

        setContent {
            MashCordTheme {
                val vm: MashCordViewModel = viewModel()
                val state by vm.uiState.collectAsState()
                var showVoiceSheet by remember { mutableStateOf(false) }
                var pendingMicAction by remember { mutableStateOf<(() -> Unit)?>(null) }

                val audioPermLauncher = rememberLauncherForActivityResult(
                    ActivityResultContracts.RequestMultiplePermissions()
                ) { grants ->
                    if (grants[Manifest.permission.RECORD_AUDIO] == true) {
                        pendingMicAction?.invoke()
                    }
                    pendingMicAction = null
                }

                fun ensureMicPermissionThen(action: () -> Unit) {
                    val hasMic = ContextCompat.checkSelfPermission(
                        this,
                        Manifest.permission.RECORD_AUDIO,
                    ) == PackageManager.PERMISSION_GRANTED
                    if (hasMic) {
                        action()
                    } else {
                        pendingMicAction = action
                        val perms = buildList {
                            add(Manifest.permission.RECORD_AUDIO)
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                add(Manifest.permission.POST_NOTIFICATIONS)
                            }
                        }.toTypedArray()
                        audioPermLauncher.launch(perms)
                    }
                }

                when (state.phase) {
                    SessionPhase.LOGIN, SessionPhase.CONNECTING -> {
                        LoginScreen(
                            connecting = state.phase == SessionPhase.CONNECTING,
                            statusBanner = state.statusBanner,
                            errorMessage = state.errorMessage,
                            nativeLoaded = state.nativeLoaded,
                            onLoginToken = { vm.loginWithToken(it) },
                            onEnterDemo = { vm.enterDemoMode() },
                        )
                    }

                    SessionPhase.READY -> {
                        ChatScreen(
                            state = state,
                            onSelectGuild = { vm.selectGuild(it) },
                            onSelectChannel = { ch: Channel ->
                                if (ch.kind == ChannelKind.VOICE) {
                                    ensureMicPermissionThen { vm.selectChannel(ch) }
                                } else {
                                    vm.selectChannel(ch)
                                }
                            },
                            onSendMessage = { vm.sendMessage(it) },
                            onOpenVoiceSettings = { showVoiceSheet = true },
                            onToggleMute = { vm.toggleMute() },
                            onToggleDeafen = { vm.toggleDeafen() },
                            onToggleSpeaker = { vm.toggleSpeakerphone() },
                            onLeaveVoice = { vm.leaveVoiceChannel() },
                            onLogout = { vm.logout() },
                            onClearError = { vm.clearError() },
                        )

                        if (showVoiceSheet) {
                            VoiceSettingsSheet(
                                settings = state.voiceSettings,
                                telemetry = state.telemetry,
                                micTestRunning = state.micTestRunning,
                                nativeLoaded = state.nativeLoaded,
                                onSelectMode = { vm.setNoiseMode(it) },
                                onAttenuationChange = { vm.setAttenuationLimit(it) },
                                onToggleMicTest = {
                                    if (state.micTestRunning) {
                                        vm.stopMicTest()
                                    } else {
                                        ensureMicPermissionThen { vm.startMicTest() }
                                    }
                                },
                                onDismiss = {
                                    vm.stopMicTest()
                                    showVoiceSheet = false
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}
