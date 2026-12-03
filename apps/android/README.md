# MashCord Android (MVP)

Native Android client built with **Jetpack Compose (Kotlin)** backed by MashCord's **Rust native core** (`crates/mashcord-mobile-ffi` → `libmashcord_mobile.so`).

## Architecture

- **UI & Android OS integration (`apps/android/`)**:
  - Jetpack Compose Material 3 dark interface (login, server rail drawer, text/voice channels, DM list, pinned active voice dock, MashKrisp Studio sheet).
  - Encrypted session token persistence via **AndroidKeyStore AES-256-GCM** (`SecureTokenStore`).
  - Temporary ephemeral WebView login handoff (`LoginScreen`) that clears cookies, cache, and storage immediately on completion or cancellation, plus manual token login and an offline **Demo + Live Mic Test** mode.
  - Android `ForegroundService` (`microphone|mediaPlayback`) to keep voice calls and MashKrisp active in the background.
  - Bounded HTTPS-only Discord REST v10 and Gateway v10 WebSocket transport (`OkHttp 4`, 2 MiB response cap, redirects disabled).
- **Rust Native Audio & Voice Core (`crates/mashcord-mobile-ffi/`)**:
  - **MashKrisp Dual-AI v3** (`mashcord-noise-suppressor`): 48 kHz DeepFilterNet3 + phase-aligned RNNoise consonant safeguard, 5 ms glitch-free hot-swap, real-time telemetry.
  - **Opus 48 kHz VoIP** encode/decode with bounded per-SSRC remote decoder LRU cache (max 64 participants).
  - **Discord Voice UDP IP Discovery** (74-byte request/response) and authenticated RTP **`aead_xchacha20_poly1305_rtpsize`** transport encryption with zeroized key material.
  - Safe `Mutex`-guarded JNI handles so concurrent UI slider changes, TX capture, and RX playback cannot race.

## Local Build

Prerequisites:
- Rust toolchain matching `Cargo.toml` (`rustup target add aarch64-linux-android`)
- `cargo-ndk` (`cargo install cargo-ndk --locked`)
- Android SDK 35 + Android NDK (API 26+)
- JDK 17 + Gradle 8.10.2

```bash
# 1. Cross-compile Rust native audio/voice core for arm64-v8a
cargo ndk -t arm64-v8a --platform 26 -o apps/android/app/src/main/jniLibs \
  build --release --locked -p mashcord-mobile-ffi

# 2. Build installable Android APK
gradle -p apps/android assembleRelease
```

Output APK: `apps/android/app/build/outputs/apk/release/app-release.apk`.

## Automated CI Build

Push/PR changes under `apps/android/` or `crates/mashcord-mobile-ffi/` trigger `.github/workflows/android-apk.yml`, which runs host Rust unit tests, cross-compiles `libmashcord_mobile.so` (`arm64-v8a`), builds `MashCord-v0.3.0-android-arm64.apk`, and uploads it as a downloadable GitHub Actions artifact.

## Protocol & Verification Notes

- Discord REST/Gateway/Voice endpoints follow documented and unofficial Discord client flows.
- Host Rust unit tests verify MashKrisp Dual-AI v3 processing, Opus + `aead_xchacha20_poly1305_rtpsize` round-trips, UDP IP discovery framing, and the 64-decoder bound.
- Live Discord account authentication, real-time Gateway chat, and live Android hardware audio/voice calls are **unverified** until exercised on a physical Android device with a real account.
