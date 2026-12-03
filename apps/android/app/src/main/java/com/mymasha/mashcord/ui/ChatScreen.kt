package com.mymasha.mashcord.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ExitToApp
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Headset
import androidx.compose.material.icons.filled.HeadsetOff
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.Tag
import androidx.compose.material.icons.filled.VolumeUp
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.mymasha.mashcord.model.ActiveVoiceCall
import com.mymasha.mashcord.model.Channel
import com.mymasha.mashcord.model.ChannelKind
import com.mymasha.mashcord.model.ChatMessage
import com.mymasha.mashcord.model.MashCordUiState
import com.mymasha.mashcord.model.NoiseMode
import kotlinx.coroutines.launch

@Composable
fun ChatScreen(
    state: MashCordUiState,
    onSelectGuild: (String?) -> Unit,
    onSelectChannel: (Channel) -> Unit,
    onSendMessage: (String) -> Unit,
    onOpenVoiceSettings: () -> Unit,
    onToggleMute: () -> Unit,
    onToggleDeafen: () -> Unit,
    onToggleSpeaker: () -> Unit,
    onLeaveVoice: () -> Unit,
    onLogout: () -> Unit,
    onClearError: () -> Unit,
) {
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    var draft by remember { mutableStateOf("") }
    val listState = rememberLazyListState()

    val messages = state.activeMessages
    LaunchedEffect(messages.size) {
        if (messages.isNotEmpty()) {
            listState.animateScrollToItem(messages.size - 1)
        }
    }

    ModalNavigationDrawer(
        drawerState = drawerState,
        drawerContent = {
            ModalDrawerSheet(
                drawerContainerColor = MashColors.BgRail,
                modifier = Modifier.width(320.dp),
            ) {
                Row(modifier = Modifier.fillMaxSize()) {
                    // Left Guild Rail (DMs + Servers)
                    LazyColumn(
                        modifier = Modifier
                            .width(68.dp)
                            .fillMaxHeight()
                            .background(MashColors.BgDeep)
                            .statusBarsPadding()
                            .navigationBarsPadding(),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        contentPadding = PaddingValues(vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        item {
                            GuildAvatarButton(
                                label = "MP",
                                selected = state.selectedGuildId == null,
                                icon = true,
                                onClick = { onSelectGuild(null) },
                            )
                        }
                        item {
                            HorizontalDivider(
                                modifier = Modifier.width(32.dp),
                                color = MashColors.Divider,
                            )
                        }
                        items(state.guilds, key = { it.id }) { guild ->
                            GuildAvatarButton(
                                label = guild.initials,
                                selected = state.selectedGuildId == guild.id,
                                icon = false,
                                onClick = { onSelectGuild(guild.id) },
                            )
                        }
                    }

                    // Right Channel List + User Footer
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxHeight()
                            .background(MashColors.BgRail)
                            .statusBarsPadding()
                            .navigationBarsPadding(),
                    ) {
                        val headerTitle = if (state.selectedGuildId == null) {
                            "Messages Privés"
                        } else {
                            state.guilds.firstOrNull { it.id == state.selectedGuildId }?.name ?: "Serveur"
                        }
                        Text(
                            text = headerTitle,
                            color = MashColors.TextPrimary,
                            fontWeight = FontWeight.Bold,
                            fontSize = 16.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 14.dp),
                        )
                        HorizontalDivider(color = MashColors.Divider)

                        LazyColumn(
                            modifier = Modifier.weight(1f),
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
                            verticalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            items(state.activeChannels, key = { it.id }) { ch ->
                                val isSelected = ch.id == state.selectedChannelId ||
                                    ch.id == state.activeCall?.channelId
                                ChannelRow(
                                    channel = ch,
                                    selected = isSelected,
                                    isLiveVoice = ch.id == state.activeCall?.channelId,
                                    onClick = {
                                        onSelectChannel(ch)
                                        scope.launch { drawerState.close() }
                                    },
                                )
                            }
                        }

                        HorizontalDivider(color = MashColors.Divider)
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(MashColors.BgDeep)
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = state.currentUser?.displayName ?: "Utilisateur",
                                    color = MashColors.TextPrimary,
                                    fontWeight = FontWeight.SemiBold,
                                    fontSize = 13.sp,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = if (state.isDemo) "Mode Démo" else "En ligne",
                                    color = MashColors.AccentGreen,
                                    fontSize = 11.sp,
                                )
                            }
                            IconButton(onClick = onOpenVoiceSettings) {
                                Icon(
                                    Icons.Default.GraphicEq,
                                    contentDescription = "Paramètres MashKrisp",
                                    tint = MashColors.AccentGreen,
                                )
                            }
                            IconButton(onClick = onLogout) {
                                Icon(
                                    Icons.AutoMirrored.Filled.ExitToApp,
                                    contentDescription = "Déconnexion",
                                    tint = MashColors.TextSecondary,
                                )
                            }
                        }
                    }
                }
            }
        },
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(MashColors.BgChat)
                .statusBarsPadding()
                .navigationBarsPadding()
                .imePadding(),
        ) {
            // Top Channel Bar
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(MashColors.BgSurface)
                    .padding(horizontal = 8.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = { scope.launch { drawerState.open() } }) {
                    Icon(Icons.Default.Menu, contentDescription = "Menu", tint = MashColors.TextPrimary)
                }
                val ch = state.selectedChannel
                Icon(
                    imageVector = if (ch?.kind == ChannelKind.DM) Icons.Default.Forum else Icons.Default.Tag,
                    contentDescription = null,
                    tint = MashColors.TextMuted,
                    modifier = Modifier.size(18.dp),
                )
                Spacer(Modifier.size(6.dp))
                Text(
                    text = ch?.name ?: "Sélectionne un salon",
                    color = MashColors.TextPrimary,
                    fontWeight = FontWeight.Bold,
                    fontSize = 16.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )

                Surface(
                    color = if (state.voiceSettings.mode != NoiseMode.OFF) {
                        MashColors.AccentGreen.copy(alpha = 0.16f)
                    } else {
                        MashColors.BgInput
                    },
                    shape = RoundedCornerShape(999.dp),
                    modifier = Modifier.clickable { onOpenVoiceSettings() },
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            Icons.Default.GraphicEq,
                            contentDescription = "MashKrisp",
                            tint = if (state.voiceSettings.mode != NoiseMode.OFF) {
                                MashColors.AccentGreen
                            } else {
                                MashColors.TextMuted
                            },
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.size(4.dp))
                        Text(
                            text = when (state.voiceSettings.mode) {
                                NoiseMode.MAXIMUM -> "IA Studio"
                                NoiseMode.BALANCED -> "RNNoise"
                                NoiseMode.OFF -> "Audio"
                            },
                            color = MashColors.TextPrimary,
                            fontSize = 12.sp,
                            fontWeight = FontWeight.SemiBold,
                        )
                    }
                }
            }

            if (state.errorMessage != null) {
                Surface(
                    color = MashColors.AccentRed.copy(alpha = 0.22f),
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onClearError() },
                ) {
                    Text(
                        text = "${state.errorMessage}  (toucher pour fermer)",
                        color = Color(0xFFFFC5C5),
                        fontSize = 12.sp,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                    )
                }
            }

            // Messages Timeline
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                if (state.loadingMessages && messages.isEmpty()) {
                    CircularProgressIndicator(
                        color = MashColors.AccentBlurple,
                        modifier = Modifier.align(Alignment.Center),
                    )
                } else if (messages.isEmpty()) {
                    Text(
                        text = "Aucun message dans ce salon.",
                        color = MashColors.TextMuted,
                        fontSize = 14.sp,
                        modifier = Modifier.align(Alignment.Center),
                    )
                } else {
                    LazyColumn(
                        state = listState,
                        modifier = Modifier.fillMaxSize(),
                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        items(messages, key = { it.id }) { msg ->
                            MessageBubble(msg)
                        }
                    }
                }
            }

            // Pinned Active Voice Call Dock
            state.activeCall?.let { call ->
                ActiveVoiceBar(
                    call = call,
                    muted = state.voiceSettings.muted,
                    deafened = state.voiceSettings.deafened,
                    speakerphone = state.voiceSettings.speakerphone,
                    noiseMode = state.voiceSettings.mode,
                    reductionDb = state.telemetry.reductionDb,
                    onToggleMute = onToggleMute,
                    onToggleDeafen = onToggleDeafen,
                    onToggleSpeaker = onToggleSpeaker,
                    onOpenVoiceSettings = onOpenVoiceSettings,
                    onHangup = onLeaveVoice,
                )
            }

            // Bottom Composer Bar
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(MashColors.BgSurface)
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    placeholder = {
                        Text(
                            text = "Envoyer un message…",
                            color = MashColors.TextMuted,
                            fontSize = 14.sp,
                        )
                    },
                    modifier = Modifier.weight(1f),
                    maxLines = 4,
                    shape = RoundedCornerShape(22.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedContainerColor = MashColors.BgInput,
                        unfocusedContainerColor = MashColors.BgInput,
                        focusedBorderColor = Color.Transparent,
                        unfocusedBorderColor = Color.Transparent,
                        focusedTextColor = MashColors.TextPrimary,
                        unfocusedTextColor = MashColors.TextPrimary,
                    ),
                )
                Spacer(Modifier.size(8.dp))
                IconButton(
                    onClick = {
                        if (draft.isNotBlank()) {
                            onSendMessage(draft)
                            draft = ""
                        }
                    },
                    enabled = draft.isNotBlank() && !state.sendingMessage,
                    modifier = Modifier
                        .size(44.dp)
                        .clip(CircleShape)
                        .background(
                            if (draft.isNotBlank()) MashColors.AccentBlurple else MashColors.BgInput
                        ),
                ) {
                    Icon(
                        Icons.AutoMirrored.Filled.Send,
                        contentDescription = "Envoyer",
                        tint = Color.White,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun GuildAvatarButton(
    label: String,
    selected: Boolean,
    icon: Boolean,
    onClick: () -> Unit,
) {
    Box(
        modifier = Modifier
            .size(48.dp)
            .clip(RoundedCornerShape(if (selected) 16.dp else 24.dp))
            .background(if (selected) MashColors.AccentBlurple else MashColors.BgSurface)
            .clickable { onClick() },
        contentAlignment = Alignment.Center,
    ) {
        if (icon) {
            Icon(Icons.Default.Forum, contentDescription = "Messages Privés", tint = Color.White)
        } else {
            Text(
                text = label,
                color = Color.White,
                fontWeight = FontWeight.Bold,
                fontSize = 15.sp,
            )
        }
    }
}

@Composable
private fun ChannelRow(
    channel: Channel,
    selected: Boolean,
    isLiveVoice: Boolean,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .background(if (selected) MashColors.BgInput else Color.Transparent)
            .clickable { onClick() }
            .padding(horizontal = 10.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = when (channel.kind) {
                ChannelKind.VOICE -> Icons.Default.VolumeUp
                ChannelKind.DM -> Icons.Default.Forum
                ChannelKind.TEXT -> Icons.Default.Tag
            },
            contentDescription = null,
            tint = if (isLiveVoice) MashColors.AccentGreen else MashColors.TextMuted,
            modifier = Modifier.size(18.dp),
        )
        Spacer(Modifier.size(8.dp))
        Text(
            text = channel.name,
            color = if (selected || isLiveVoice) MashColors.TextPrimary else MashColors.TextSecondary,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            fontSize = 14.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (isLiveVoice) {
            Text(
                text = "LIVE",
                color = MashColors.AccentGreen,
                fontSize = 10.sp,
                fontWeight = FontWeight.Bold,
            )
        }
    }
}

@Composable
private fun MessageBubble(msg: ChatMessage) {
    Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top) {
        Box(
            modifier = Modifier
                .size(36.dp)
                .clip(CircleShape)
                .background(MashColors.AccentBlurple.copy(alpha = 0.75f)),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = msg.authorName.take(1).uppercase(),
                color = Color.White,
                fontWeight = FontWeight.Bold,
                fontSize = 14.sp,
            )
        }
        Spacer(Modifier.size(10.dp))
        Column(modifier = Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = msg.authorName,
                    color = MashColors.TextPrimary,
                    fontWeight = FontWeight.SemiBold,
                    fontSize = 14.sp,
                )
                if (msg.timestampLabel.isNotBlank()) {
                    Spacer(Modifier.size(8.dp))
                    Text(
                        text = msg.timestampLabel,
                        color = MashColors.TextMuted,
                        fontSize = 11.sp,
                    )
                }
            }
            Spacer(Modifier.height(2.dp))
            Text(
                text = msg.content,
                color = MashColors.TextSecondary,
                fontSize = 14.sp,
                lineHeight = 20.sp,
            )
        }
    }
}

@Composable
private fun ActiveVoiceBar(
    call: ActiveVoiceCall,
    muted: Boolean,
    deafened: Boolean,
    speakerphone: Boolean,
    noiseMode: NoiseMode,
    reductionDb: Float,
    onToggleMute: () -> Unit,
    onToggleDeafen: () -> Unit,
    onToggleSpeaker: () -> Unit,
    onOpenVoiceSettings: () -> Unit,
    onHangup: () -> Unit,
) {
    Surface(
        color = MashColors.BgRail,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(
                modifier = Modifier
                    .weight(1f)
                    .clickable { onOpenVoiceSettings() },
            ) {
                Text(
                    text = "${call.status.label} · ${call.channelName}",
                    color = MashColors.AccentGreen,
                    fontWeight = FontWeight.Bold,
                    fontSize = 12.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = "${noiseMode.label} (−${reductionDb.toInt()} dB)",
                    color = MashColors.TextSecondary,
                    fontSize = 11.sp,
                )
            }
            IconButton(onClick = onToggleMute) {
                Icon(
                    if (muted) Icons.Default.MicOff else Icons.Default.Mic,
                    contentDescription = "Micro",
                    tint = if (muted) MashColors.AccentRed else MashColors.TextPrimary,
                )
            }
            IconButton(onClick = onToggleDeafen) {
                Icon(
                    if (deafened) Icons.Default.HeadsetOff else Icons.Default.Headset,
                    contentDescription = "Casque",
                    tint = if (deafened) MashColors.AccentRed else MashColors.TextPrimary,
                )
            }
            IconButton(onClick = onToggleSpeaker) {
                Icon(
                    Icons.Default.VolumeUp,
                    contentDescription = "Haut-parleur",
                    tint = if (speakerphone) MashColors.AccentBlurple else MashColors.TextMuted,
                )
            }
            IconButton(onClick = onHangup) {
                Icon(
                    Icons.Default.CallEnd,
                    contentDescription = "Raccrocher",
                    tint = MashColors.AccentRed,
                )
            }
        }
    }
}
