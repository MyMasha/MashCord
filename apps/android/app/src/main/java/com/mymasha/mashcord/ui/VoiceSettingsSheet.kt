package com.mymasha.mashcord.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.mymasha.mashcord.model.NoiseMode
import com.mymasha.mashcord.model.VoiceSettings
import com.mymasha.mashcord.nativebridge.AudioTelemetry
import kotlin.math.roundToInt

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VoiceSettingsSheet(
    settings: VoiceSettings,
    telemetry: AudioTelemetry,
    micTestRunning: Boolean,
    nativeLoaded: Boolean,
    onSelectMode: (NoiseMode) -> Unit,
    onAttenuationChange: (Float) -> Unit,
    onToggleMicTest: () -> Unit,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = MashColors.BgRail,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .navigationBarsPadding()
                .padding(bottom = 24.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(
                        Icons.Default.GraphicEq,
                        contentDescription = null,
                        tint = MashColors.AccentGreen,
                    )
                    Spacer(Modifier.size(8.dp))
                    Text(
                        text = "MashKrisp IA Studio",
                        color = MashColors.TextPrimary,
                        fontSize = 19.sp,
                        fontWeight = FontWeight.Bold,
                    )
                }

                val badgeColor = when (settings.mode) {
                    NoiseMode.MAXIMUM -> MashColors.AccentGreen
                    NoiseMode.BALANCED -> MashColors.AccentBlurple
                    NoiseMode.OFF -> MashColors.TextMuted
                }
                Surface(
                    color = badgeColor.copy(alpha = 0.18f),
                    shape = RoundedCornerShape(999.dp),
                ) {
                    Text(
                        text = when (settings.mode) {
                            NoiseMode.MAXIMUM -> "DUAL-AI v3 ACTIF"
                            NoiseMode.BALANCED -> "RNNOISE ACTIF"
                            NoiseMode.OFF -> "DÉSACTIVÉ"
                        },
                        color = badgeColor,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.Bold,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                    )
                }
            }

            Spacer(Modifier.height(6.dp))
            Text(
                text = if (nativeLoaded) {
                    "Séparation continue voix/bruit 48 kHz en Rust natif (zéro télémétrie, bascule à chaud 5 ms)."
                } else {
                    "Bibliothèque native ARM64 non chargée dans cette build."
                },
                color = MashColors.TextSecondary,
                fontSize = 13.sp,
            )

            Spacer(Modifier.height(16.dp))
            Text(
                text = "MODE DE SUPPRESSION DE BRUIT",
                color = MashColors.TextMuted,
                fontSize = 11.sp,
                fontWeight = FontWeight.Bold,
            )
            Spacer(Modifier.height(8.dp))

            NoiseMode.entries.forEach { mode ->
                val selected = settings.mode == mode
                Surface(
                    color = if (selected) MashColors.BgSurface else MashColors.BgDeep,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = 4.dp)
                        .border(
                            width = if (selected) 1.5.dp else 1.dp,
                            color = if (selected) MashColors.AccentBlurple else MashColors.Divider,
                            shape = RoundedCornerShape(12.dp),
                        )
                        .clickable { onSelectMode(mode) },
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = selected, onClick = { onSelectMode(mode) })
                        Spacer(Modifier.size(6.dp))
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = mode.label,
                                color = MashColors.TextPrimary,
                                fontWeight = FontWeight.SemiBold,
                                fontSize = 14.sp,
                            )
                            Text(
                                text = mode.subtitle,
                                color = MashColors.TextSecondary,
                                fontSize = 12.sp,
                            )
                        }
                    }
                }
            }

            if (settings.mode == NoiseMode.MAXIMUM) {
                Spacer(Modifier.height(14.dp))
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "Limite d'atténuation (pause)",
                        color = MashColors.TextPrimary,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Medium,
                    )
                    Text(
                        text = "${settings.attenuationLimitDb.roundToInt()} dB",
                        color = MashColors.AccentGreen,
                        fontWeight = FontWeight.Bold,
                        fontSize = 14.sp,
                    )
                }
                Slider(
                    value = settings.attenuationLimitDb,
                    onValueChange = onAttenuationChange,
                    valueRange = 12f..100f,
                )
                Text(
                    text = "Pendant la parole, le plafond reste automatiquement limité à 20 dB + filet RNNoise pour ne jamais couper les mots.",
                    color = MashColors.TextMuted,
                    fontSize = 11.sp,
                )
            }

            Spacer(Modifier.height(18.dp))
            Surface(
                color = MashColors.BgDeep,
                shape = RoundedCornerShape(14.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(14.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = "Test Micro en direct (Loopback)",
                                color = MashColors.TextPrimary,
                                fontWeight = FontWeight.SemiBold,
                                fontSize = 14.sp,
                            )
                            Text(
                                text = "Écoute ta voix traitée en temps réel (casque recommandé)",
                                color = MashColors.TextMuted,
                                fontSize = 12.sp,
                            )
                        }
                        Spacer(Modifier.size(8.dp))
                        Button(
                            onClick = onToggleMicTest,
                            shape = RoundedCornerShape(10.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = if (micTestRunning) MashColors.AccentRed else MashColors.AccentBlurple,
                            ),
                        ) {
                            Icon(
                                if (micTestRunning) Icons.Default.Stop else Icons.Default.Mic,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                            )
                            Spacer(Modifier.size(4.dp))
                            Text(if (micTestRunning) "Arrêter" else "Tester")
                        }
                    }

                    Spacer(Modifier.height(14.dp))
                    LevelMeterRow(
                        label = "Entrée micro brute",
                        db = telemetry.inputDb,
                        color = MashColors.AccentAmber,
                    )
                    Spacer(Modifier.height(8.dp))
                    LevelMeterRow(
                        label = "Sortie MashKrisp",
                        db = telemetry.outputDb,
                        color = MashColors.AccentGreen,
                    )

                    Spacer(Modifier.height(12.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        TelemetryPill(
                            text = "Réduction -${telemetry.reductionDb.roundToInt()} dB",
                            color = MashColors.AccentGreen,
                        )
                        TelemetryPill(
                            text = if (telemetry.speechActive) "VAD : PAROLE" else "VAD : PAUSE",
                            color = if (telemetry.speechActive) MashColors.AccentBlurple else MashColors.TextMuted,
                        )
                        TelemetryPill(
                            text = "Sol ${telemetry.noiseFloorDb.roundToInt()} dB",
                            color = MashColors.TextSecondary,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun LevelMeterRow(label: String, db: Float, color: Color) {
    val fraction = ((db + 75f) / 75f).coerceIn(0f, 1f)
    Column {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(label, color = MashColors.TextSecondary, fontSize = 12.sp)
            Text("${db.roundToInt()} dBFS", color = MashColors.TextPrimary, fontSize = 12.sp)
        }
        Spacer(Modifier.height(4.dp))
        LinearProgressIndicator(
            progress = { fraction },
            modifier = Modifier
                .fillMaxWidth()
                .height(8.dp)
                .clip(RoundedCornerShape(999.dp)),
            color = color,
            trackColor = MashColors.BgSurface,
        )
    }
}

@Composable
private fun TelemetryPill(text: String, color: Color) {
    Surface(
        color = color.copy(alpha = 0.16f),
        shape = RoundedCornerShape(8.dp),
    ) {
        Text(
            text = text,
            color = color,
            fontSize = 11.sp,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
        )
    }
}
