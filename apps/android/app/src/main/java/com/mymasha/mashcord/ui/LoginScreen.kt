package com.mymasha.mashcord.ui

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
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
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Science
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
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
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean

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

private const val DISCORD_LOGIN_URL = "https://discord.com/login"
private const val WEBVIEW_CHROME_UA =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36"

private fun isAllowedAuthHost(host: String): Boolean {
    val h = host.lowercase()
    return h == "discord.com" ||
        h.endsWith(".discord.com") ||
        h == "discordapp.com" ||
        h.endsWith(".discordapp.com") ||
        h == "hcaptcha.com" ||
        h.endsWith(".hcaptcha.com") ||
        h == "cloudflare.com" ||
        h.endsWith(".cloudflare.com")
}

private fun buildHandoffScript(capability: String): String =
    """
    (function() {
      if (window !== window.top || location.origin !== "https://discord.com") return;
      if (window.__mashcordHandoffInstalled) return;
      window.__mashcordHandoffInstalled = true;
      var capability = "$capability";
      var delivered = false;
      var opened = Date.now();
      function allowed(value) {
        try {
          var u = new URL(value, location.href);
          return u.origin === "https://discord.com" && /^\/api\/v\d+\//.test(u.pathname);
        } catch (e) { return false; }
      }
      function deliver(value) {
        if (delivered || Date.now() - opened > 600000) return;
        if (typeof value !== "string" || value.length < 16 || value.length > 2048 || /\s/.test(value)) return;
        delivered = true;
        if (window.MashCordAuth && window.MashCordAuth.onAuthHeader) {
          window.MashCordAuth.onAuthHeader(capability, value);
        }
      }
      var destinations = new WeakMap();
      var origOpen = XMLHttpRequest.prototype.open;
      var origSetHeader = XMLHttpRequest.prototype.setRequestHeader;
      XMLHttpRequest.prototype.open = function(method, url) {
        destinations.set(this, allowed(url));
        return origOpen.apply(this, arguments);
      };
      XMLHttpRequest.prototype.setRequestHeader = function(name, value) {
        if (destinations.get(this) && String(name).toLowerCase() === "authorization") {
          deliver(value);
        }
        return origSetHeader.apply(this, arguments);
      };
      var origFetch = window.fetch;
      if (typeof origFetch === "function") {
        window.fetch = function(input, init) {
          try {
            var target = (input && typeof input === "object" && input.url) ? input.url : input;
            if (allowed(target)) {
              var headers = new Headers((init && init.headers) || (input && input.headers) || undefined);
              deliver(headers.get("authorization"));
            }
          } catch (e) {}
          return origFetch.apply(this, arguments);
        };
      }
    })();
    """.trimIndent()

/**
 * Temporary ephemeral WebView restricted to discord.com/login and hCaptcha/Cloudflare challenge
 * origins for user-driven sign-in handoff. Observes only same-origin Discord API Authorization
 * headers (never reads localStorage) and clears all cookies/storage immediately on exit.
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun EphemeralDiscordWebLogin(
    onTokenReceived: (String) -> Unit,
    onCancel: () -> Unit,
) {
    var webViewRef by remember { mutableStateOf<WebView?>(null) }
    var loadProgress by remember { mutableIntStateOf(0) }
    var webError by remember { mutableStateOf<String?>(null) }
    val capability = remember { UUID.randomUUID().toString() }
    val delivered = remember { AtomicBoolean(false) }

    fun deliverTokenOnce(raw: String) {
        val clean = raw.trim().removeSurrounding("\"")
        if (clean.length !in 16..2048 || clean.any { it.isWhitespace() }) return
        if (delivered.compareAndSet(false, true)) {
            webViewRef?.post { onTokenReceived(clean) }
        }
    }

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
            CookieManager.getInstance().flush()
            WebStorage.getInstance().deleteAllData()
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(MashColors.BgDeep)
            .systemBarsPadding()
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(MashColors.BgRail)
                .padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = "Connexion sécurisée Discord",
                    color = MashColors.TextPrimary,
                    fontWeight = FontWeight.SemiBold,
                    fontSize = 15.sp,
                )
                if (loadProgress in 1..99) {
                    Text(
                        text = "Chargement de discord.com… $loadProgress%",
                        color = MashColors.TextMuted,
                        fontSize = 11.sp,
                    )
                }
            }
            IconButton(
                onClick = {
                    webError = null
                    webViewRef?.loadUrl(DISCORD_LOGIN_URL)
                },
            ) {
                Icon(Icons.Default.Refresh, contentDescription = "Recharger", tint = MashColors.TextSecondary)
            }
            IconButton(onClick = onCancel) {
                Icon(Icons.Default.Close, contentDescription = "Fermer", tint = MashColors.TextSecondary)
            }
        }

        if (loadProgress in 1..99) {
            LinearProgressIndicator(
                progress = { loadProgress / 100f },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(2.dp),
                color = MashColors.AccentBlurple,
                trackColor = MashColors.BgRail,
            )
        }

        if (webError != null) {
            Surface(
                color = MashColors.AccentRed.copy(alpha = 0.22f),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = webError ?: "",
                    color = Color(0xFFFFC5C5),
                    fontSize = 12.sp,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                )
            }
        }

        AndroidView(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .background(MashColors.BgDeep),
            factory = { ctx ->
                WebView(ctx).apply {
                    layoutParams = ViewGroup.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.MATCH_PARENT,
                    )
                    setBackgroundColor(0xFF1E1F22.toInt())

                    val cm = CookieManager.getInstance()
                    cm.setAcceptCookie(true)
                    cm.setAcceptThirdPartyCookies(this, true)

                    settings.javaScriptEnabled = true
                    settings.domStorageEnabled = true
                    settings.useWideViewPort = true
                    settings.loadWithOverviewMode = true
                    settings.setSupportZoom(true)
                    settings.builtInZoomControls = true
                    settings.displayZoomControls = false
                    settings.mediaPlaybackRequiresUserGesture = false
                    settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                    settings.cacheMode = WebSettings.LOAD_DEFAULT
                    settings.allowFileAccess = false
                    settings.allowContentAccess = false
                    settings.userAgentString = WEBVIEW_CHROME_UA

                    val bridge = object {
                        @JavascriptInterface
                        fun onAuthHeader(cap: String, token: String) {
                            if (cap == capability) {
                                deliverTokenOnce(token)
                            }
                        }
                    }
                    addJavascriptInterface(bridge, "MashCordAuth")

                    webChromeClient = object : WebChromeClient() {
                        override fun onProgressChanged(view: WebView?, newProgress: Int) {
                            loadProgress = newProgress
                        }
                    }

                    val handoffJs = buildHandoffScript(capability)

                    webViewClient = object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(
                            view: WebView?,
                            request: WebResourceRequest?,
                        ): Boolean {
                            val uri = request?.url ?: return true
                            val scheme = uri.scheme?.lowercase() ?: return true
                            if (scheme == "about") return false
                            if (scheme != "https") return true
                            val host = uri.host ?: return true
                            return !isAllowedAuthHost(host)
                        }

                        override fun onPageStarted(view: WebView?, url: String?, favicon: Bitmap?) {
                            webError = null
                            if (url != null && url.startsWith("https://discord.com/")) {
                                view?.evaluateJavascript(handoffJs, null)
                            }
                        }

                        override fun onPageFinished(view: WebView?, url: String?) {
                            if (url != null && url.startsWith("https://discord.com/")) {
                                view?.evaluateJavascript(handoffJs, null)
                            }
                        }

                        override fun shouldInterceptRequest(
                            view: WebView?,
                            request: WebResourceRequest?,
                        ): WebResourceResponse? {
                            val uri = request?.url
                            if (uri != null &&
                                uri.scheme == "https" &&
                                uri.host == "discord.com" &&
                                (uri.path?.startsWith("/api/v") == true)
                            ) {
                                val auth = request.requestHeaders?.entries
                                    ?.firstOrNull { it.key.equals("authorization", ignoreCase = true) }
                                    ?.value
                                if (!auth.isNullOrBlank()) {
                                    deliverTokenOnce(auth)
                                }
                            }
                            return super.shouldInterceptRequest(view, request)
                        }

                        override fun onReceivedError(
                            view: WebView?,
                            request: WebResourceRequest?,
                            error: WebResourceError?,
                        ) {
                            if (request?.isForMainFrame == true) {
                                val desc = error?.description?.toString() ?: "Erreur réseau WebView"
                                webError = "Impossible de charger discord.com : $desc"
                            }
                        }
                    }

                    loadUrl(DISCORD_LOGIN_URL)
                    webViewRef = this
                }
            },
        )
    }
}
