# Animated anime themes & voice/stream stability evidence

Baseline: `ffb43b4` (clean `main`, matching `origin/main`). Both demo binaries were built
with Rust 1.99.1 (`--locked -p mashcord --bin mashcord --features demo`, voice included).

These are native X11 window captures of synthetic `--demo` content on Linux x86-64 using
Lavapipe software Vulkan (`llvmpipe`, LLVM 20.1.2) inside `xvfb-run -a -s "-screen 0 1120x760x24"`
with isolated XDG/TMP directories and default 100% scale. No Discord account, network,
microphone, or capture session was used.

- `before.png` (`ffb43b4`): `--demo --demo-settings=themes`, searching `"Animated"`. Baseline
  has no animated anime starter themes (`No matches`).
- `after.png` (this branch): identical `--demo --demo-settings=themes` search `"Animated"`,
  showing all five new animated anime themes with custom 16:9 cover artwork:
  `Alya Kujou · Animated`, `Frieren · Animated`, `Masha Kujou · Animated`, `Rem · Animated`,
  and `Zero Two · Animated`.
- `after-masha-preview.png` (this branch): clicking the cover artwork of
  `Masha Kujou · Animated` opens live theme preview over the synthetic workspace with the
  animated WebP background rendered behind translucent glass panels. Two consecutive frames
  captured 900 ms apart differed across 13,222 / 851,200 pixels (1.55%), confirming live
  GPU frame advancement.
