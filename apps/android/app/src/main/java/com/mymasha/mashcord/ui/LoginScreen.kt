package com.mymasha.mashcord.ui

import android.annotation.SuppressLint
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
import android.webkit.WebResourceRequest
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.Login
import androidx.compose.material.icons.filled.Science
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView

@Composable
fun LoginScreen(
    connecting: Boolean,
    statusBanner: String?,
    errorMessage: String?,
    nativeLoaded: Boolean,
    onLoginToken: (String) -> Unit,
    onEnterDemo: () -> Unit,
) {
    var showWebLogin by remember { mutableStateOf(false) }
    var showTokenInput by remember { mutableStateOf(false) }
    var tokenText by remember { mutableStateOf("") }

    if (showWebLogin) {
        EphemeralDiscordWebLogin(
            onTokenReceived = { token ->
                showWebLogin = false
                onLoginToken(token)
            },
            onCancel = { showWebLogin = false },
        )
        return
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(MashColors.BgDeep)
            .systemBarsPadding()
            .imePadding(),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(
                modifier = Modifier
                    .size(76.dp)
                    .clip(CircleShape)
                    .background(MashColors.AccentBlurple),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Default.GraphicEq,
                    contentDescription = "MashCord",
                    tint = Color.White,
                    modifier = Modifier.size(42.dp),
                )
            }

            Spacer(Modifier.height(16.dp))
            Text(
                text = "MashCord Mobile",
                color = MashColors.TextPrimary,
                fontSize = 28.sp,
                fontWeight = FontWeight.Bold,
            )
            Text(
                text = "Client natif Rust + MashKrisp Dual-AI v3",
                color = MashColors.TextSecondary,
                fontSize = 14.sp,
            )
            Spacer(Modifier.height(8.dp))
            Surface(
                color = if (nativeLoaded) MashColors.AccentGreen.copy(alpha = 0.16f)
                else MashColors.AccentAmber.copy(alpha = 0.16f),
                shape = RoundedCornerShape(999.dp),
            ) {
                Text(
                    text = if (nativeLoaded) "Moteur Rust ARM64 prêt (DeepFilterNet3 + RNNoise)"
                    else "Mode UI sans libmashcord_mobile.so",
                    color = if (nativeLoaded) MashColors.AccentGreen else MashColors.AccentAmber,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 5.dp),
                )
            }

            Spacer(Modifier.height(28.dp))

            if (errorMessage != null) {
                Surface(
                    color = MashColors.AccentRed.copy(alpha = 0.18f),
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = errorMessage,
                        color = Color(0xFFFFB4B4),
                        fontSize = 13.sp,
                        modifier = Modifier.padding(14.dp),
                    )
                }
                Spacer(Modifier.height(16.dp))
            }

            if (connecting) {
                CircularProgressIndicator(color = MashColors.AccentBlurple)
                Spacer(Modifier.height(12.dp))
                Text(
                    text = statusBanner ?: "Connexion…",
                    color = MashColors.TextSecondary,
                    fontSize = 14.sp,
                )
            } else {
                Button(
                    onClick = { showWebLogin = true },
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(52.dp),
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = MashColors.AccentBlurple),
                ) {
                    Icon(Icons.Default.Login, contentDescription = null)
                    Spacer(Modifier.size(8.dp))
                    Text("Se connecter avec Discord", fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
                }

                Spacer(Modifier.height(12.dp))

                OutlinedButton(
                    onClick = onEnterDemo,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(50.dp),
                    shape = RoundedCornerShape(14.dp),
                ) {
                    Icon(Icons.Default.Science, contentDescription = null, tint = MashColors.AccentGreen)
                    Spacer(Modifier.size(8.dp))
                    Text(
                        "Mode Démo + Test Micro MashKrisp",
                        color = MashColors.TextPrimary,
                        fontWeight = FontWeight.Medium,
                    )
                }

                Spacer(Modifier.height(16.dp))

                TextButton(onClick = { showTokenInput = !showTokenInput }) {
                    Icon(Icons.Default.Key, contentDescription = null, tint = MashColors.TextMuted)
                    Spacer(Modifier.size(6.dp))
                    Text(
                        if (showTokenInput) "Masquer la connexion par token" else "Connexion avancée par token",
                        color = MashColors.TextMuted,
                        fontSize = 13.sp,
                    )
                }

                if (showTokenInput) {
                    Spacer(Modifier.height(8.dp))
                    OutlinedTextField(
                        value = tokenText,
                        onValueChange = { tokenText = it },
                        label = { Text("Token de session Discord") },
                        singleLine = true,
                        visualTransformation = PasswordVisualTransformation(),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Spacer(Modifier.height(10.dp))
                    Button(
                        onClick = { onLoginToken(tokenText) },
                        enabled = tokenText.isNotBlank(),
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(12.dp),
                    ) {
                        Text("Connexion directe")
                    }
                }
            }

            Spacer(Modifier.height(24.dp))
            Text(
                text = "Token chiffré localement via AndroidKeyStore AES-256-GCM. Zéro télémétrie.",
                color = MashColors.TextMuted,
                fontSize = 12.sp,
            )
        }
    }
}

/**
 * Temporary ephemeral WebView restricted to discord.com/login for user-driven sign-in handoff.
 * Cleared and destroyed immediately once authentication completes or is cancelled.
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun EphemeralDiscordWebLogin(
    onTokenReceived: (String) -> Unit,
    onCancel: () -> Unit,
) {
    var webViewRef by remember { mutableStateOf<WebView?>(null) }

    DisposableEffect(Unit) {
        onDispose {
            webViewRef?.let { wv ->
                wv.stopLoading()
                wv.clearHistory()
                wv.clearCache(true)
                wv.loadUrl("about:blank")
                wv.destroy()
            }
            CookieManager.getInstance().removeAllCookies(null)
            WebStorage.getInstance().deleteAllData()
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(MashColors.BgDeep)
            .systemBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(MashColors.BgRail)
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = "Connexion sécurisée Discord",
                color = MashColors.TextPrimary,
                fontWeight = FontWeight.SemiBold,
                fontSize = 15.sp,
            )
            IconButton(onClick = onCancel) {
                Icon(Icons.Default.Close, contentDescription = "Fermer", tint = MashColors.TextSecondary)
            }
        }

        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { ctx ->
                WebView(ctx).apply {
                    settings.javaScriptEnabled = true
                    settings.domStorageEnabled = true
                    settings.allowFileAccess = false
                    settings.allowContentAccess = false

                    val bridge = object {
                        @JavascriptInterface
                        fun onAuthToken(token: String) {
                            val clean = token.trim().removeSurrounding("\"")
                            if (clean.length in 24..512) {
                                post { onTokenReceived(clean) }
                            }
                        }
                    }
                    addJavascriptInterface(bridge, "MashCordAuth")

                    webViewClient = object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(
                            view: WebView?,
                            request: WebResourceRequest?,
                        ): Boolean {
                            val host = request?.url?.host?.lowercase() ?: return true
                            val allowed = host == "discord.com" ||
                                host.endsWith(".discord.com") ||
                                host.endsWith(".hcaptcha.com") ||
                                host.endsWith(".cloudflare.com")
                            return !allowed
                        }

                        override fun onPageFinished(view: WebView?, url: String?) {
                            val current = url ?: return
                            if (current.startsWith("https://discord.com/channels") ||
                                current.startsWith("https://discord.com/app")
                            ) {
                                view?.evaluateJavascript(
                                    """
                                    (function() {
                                      try {
                                        var f = document.createElement('iframe');
                                        document.body.appendChild(f);
                                        var t = f.contentWindow.localStorage.getItem('token');
                                        f.remove();
                                        if (t) { window.MashCordAuth.onAuthToken(t); }
                                      } catch (e) {}
                                    })();
                                    """.trimIndent(),
                                    null,
                                )
                            }
                        }
                    }

                    loadUrl("https://discord.com/login")
                    webViewRef = this
                }
            },
        )
    }
}
