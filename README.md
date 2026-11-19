<p align="center">
  <img src="docs/logo.png" alt="MashCord Logo" width="128" height="128" />
</p>

<h1 align="center">MashCord — Pro Edition</h1>

<p align="center">
  <strong>Client Discord natif ultra-rapide écrit en Rust (egui + wgpu), conçu par <a href="https://github.com/MyMasha">MyMasha</a>.</strong><br/>
  <em>Zéro Electron • Coffre de tokens chiffrés dans <code>%APPDATA%\.MashCord</code> • Compatibilité BetterDiscord, Vencord &amp; Equicord • Voix &amp; Stream 60 FPS</em>
</p>

<h3 align="center">
  <a href="https://discord.gg/xCtX7NTj53">💬 Rejoindre le serveur Discord officiel MashCord</a>
</h3>

<p align="center">
  <a href="https://discord.gg/xCtX7NTj53"><img src="https://img.shields.io/badge/Discord-MashCord%20Community-5865F2?logo=discord&logoColor=white" alt="Discord Server" /></a>
  <a href="https://github.com/MyMasha/MashCord/releases"><img src="https://img.shields.io/github/v/release/MyMasha/MashCord?label=Release&color=7C3AED&logo=github" alt="GitHub Release" /></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-1.99.1-38BDF8.svg?logo=rust" alt="Rust 1.99.1" /></a>
  <a href="crates/ui"><img src="https://img.shields.io/badge/Renderer-egui%20%2B%20wgpu-8B5CF6.svg" alt="egui + wgpu" /></a>
  <a href="crates/extensions"><img src="https://img.shields.io/badge/Compat-BetterDiscord%20%7C%20Vencord%20%7C%20Equicord-EC4899.svg" alt="Plugin & Theme Compatibility" /></a>
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-22C55E.svg" alt="License" /></a>
</p>

<p align="center">
  <a href="#-téléchargement--installation-windows"><strong>📥 Télécharger</strong></a> &nbsp;•&nbsp;
  <a href="#-nouveautés-mashcord-pro"><strong>🔥 Fonctionnalités Pro</strong></a> &nbsp;•&nbsp;
  <a href="#-plugins--thèmes-betterdiscord--vencord--equicord"><strong>🎨 Plugins &amp; Thèmes</strong></a> &nbsp;•&nbsp;
  <a href="#-architecture-du-dossier-mashcord-roaming"><strong>🔐 Dossier .MashCord</strong></a> &nbsp;•&nbsp;
  <a href="#-performances-mesurées"><strong>📊 Benchmarks</strong></a> &nbsp;•&nbsp;
  <a href="#️-compilation-rapide"><strong>🛠️ Build</strong></a>
</p>

<p align="center">
  <img src="docs/preview.png" alt="MashCord Desktop Interface" width="900" style="max-width: 100%; height: auto; border-radius: 10px;" />
</p>

---

> [!WARNING]
> **Client indépendant et non affilié à Discord.**
> MashCord se connecte directement aux passerelles publiques et endpoints REST de Discord avec votre compte existant. L'utilisation d'un client tiers non officiel comporte un risque vis-à-vis des Conditions d'Utilisation de Discord. Consultez la [matrice de compatibilité](docs/discord-compatibility.md) et la [politique de stockage](docs/storage-policy.md).

---

## 📥 Téléchargement & Installation (Windows)

Les binaires pré-compilés pour Windows 10 / 11 (64-bit) sont disponibles directement sur la page [**GitHub Releases**](https://github.com/MyMasha/MashCord/releases/tag/v0.2.0-pro) :

| Format | Fichier | Description |
| :--- | :--- | :--- |
| **Installateur Windows (`installateur.exe`)** | [**`installateur.exe`**](https://github.com/MyMasha/MashCord/raw/release-binaries/v0.2.0-pro/installateur.exe) | Installe MashCord dans `%LOCALAPPDATA%\Programs\MashCord`, initialise `%APPDATA%\.MashCord`, crée les raccourcis Bureau & Menu Démarrer et lance l'application. |
| **Exécutable & Mise à jour (`windows.exe`)** | [**`windows.exe`**](https://github.com/MyMasha/MashCord/raw/release-binaries/v0.2.0-pro/windows.exe) | Déploie ou met à jour directement MashCord et le lance immédiatement sans assistant d'installation. |
| **Package Auto-Updater (`.zip`)** | [**`mashcord-v0.2.0-pro-Windows-X64.zip`**](https://github.com/MyMasha/MashCord/raw/release-binaries/v0.2.0-pro/mashcord-v0.2.0-pro-Windows-X64.zip) | Archive de mise à jour automatique (`Updater`) accompagnée de [`SHA256SUMS.txt`](https://github.com/MyMasha/MashCord/raw/release-binaries/v0.2.0-pro/SHA256SUMS.txt). |

---

## 🔥 Nouveautés MashCord Pro

- ⚡ **Moteur Natif Rust (`egui` + `wgpu`) Optimisé**
  - Aucune surcharge Electron, Chromium ou Node.js.
  - Cache d'atlas de glyphes Twemoji, cache LRU des modules WebAssembly compilés, mise en cache du rééchantillonnage d'images et réduction des allocations mémoire sur chaque frame.
- 🔐 **Dossier `.MashCord` dans `Roaming` & Tokens Chiffrés**
  - Création automatique de `%APPDATA%\.MashCord` (`C:\Users\<User>\AppData\Roaming\.MashCord`).
  - Tous les tokens de connexion sont sauvegardés de manière **chiffrée et authentifiée** (`ChaCha20-MAC` au format `MASHCORD_ENC_V1`) dans `%APPDATA%\.MashCord\tokens\`, en complément du gestionnaire d'identifiants du système.
- 🎨 **13 Thèmes Pro Intégrés & Import `.theme.css`**
  - Inclut d'office **Cyberpunk Neon**, **Dracula Pro**, **Catppuccin Mocha**, **Tokyo Night**, **Ocean**, **Midnight**, **Rose**, **Forest**, **Latte**, **Golden**, **Katana**, **Obsidian** et **Teal**.
  - Importation directe des thèmes **BetterDiscord**, **Vencord** et **Equicord** (`.theme.css` / `.css`).
- 🧩 **7 Plugins Intégrés & Pont de Compatibilité BetterDiscord / Vencord / Equicord**
  - Inclut d'office **Message Delete Protector** (garde les messages supprimés visibles en rouge), **View Raw Message**, **Custom Rich Presence (RPC)**, **Text Commands** (`/shrug`, `/tableflip`, `/lenny`, `/spoiler`, `/upper`), **Member Profile Inspector**, **Channel Activity Radar** et **Offline Composer Tools**.
  - Importation des fichiers `.plugin.js` (BetterDiscord) et `definePlugin({...})` (Vencord / Equicord) convertis à la volée en modules WebAssembly sandboxés.
- 🎙️ **Appels Vocaux, Vidéo & Partage d'Écran 60 FPS**
  - Appels DM, groupes et salons vocaux serveurs avec codec Opus, chiffrement de bout en bout **DAVE v1**, annulation d'écho **Sonora AEC3** et réduction de bruit **RNNoise**.
  - Partage d'écran fluide jusqu'en 4K / 60 FPS avec décodage matériel DirectX / D3D11 / VideoToolbox / VA-API.
- 🪟 **Barre de Titre Native & Glissement Instantané**
  - Déplacement fluide de la fenêtre depuis le haut de l'écran dès l'écran de connexion initial, l'écran de restauration de session et la vue principale.

---

## 🎨 Plugins & Thèmes (BetterDiscord / Vencord / Equicord)

### Comment importer un thème ou plugin existant ?

Vous disposez de **deux méthodes** simples :

1. **Depuis l'interface MashCord** :
   - Ouvrez **Paramètres → Extensions** (ou la boutique de thèmes) puis cliquez sur **Importer une extension**.
   - Sélectionnez n'importe quel fichier `.mashcord-extension`, `.json`, `.theme.css`, `.css`, `.plugin.js`, `.js`, `.ts` ou `.tsx`.
2. **Par glisser-déposer dans `%APPDATA%\.MashCord`** :
   - Déposez vos fichiers `.theme.css` dans `%APPDATA%\.MashCord\themes\`.
   - Déposez vos fichiers `.plugin.js` ou `.mashcord-extension` dans `%APPDATA%\.MashCord\plugins\`.
   - Ils sont automatiquement détectés, convertis et installés au chargement !

### Thèmes Pro inclus par défaut

| Thème | Style |
| :--- | :--- |
| **Cyberpunk Neon** | Surfaces abyssales `#070810` avec accents magenta électrique `#FF2A85` et cyan néon `#00F0FF` |
| **Dracula Pro** | Palette Dracula sombre `#191A21` / `#282A36` avec accents violets `#BD93F9` et roses `#FF79C6` |
| **Catppuccin Mocha** | Pastels sombres apaisants `#11111B` / `#1E1E2E` avec accents Mauve `#CBA6F7` |
| **Tokyo Night** | Lumières nocturnes de Tokyo `#13141C` / `#1A1B26` avec accents indigo `#7AA2F7` |
| **Midnight / Obsidian / Katana / Ocean / Forest / Rose / Teal / Golden / Latte** | Collection complète de palettes sombres et claires personnalisables dans l'éditeur de thèmes intégré |

---

## 🔐 Architecture du dossier `.MashCord` (Roaming)

Au lancement ou lors de l'installation via `MashCord-Setup.exe`, MashCord structure ses données dans `%APPDATA%\.MashCord` (`C:\Users\<User>\AppData\Roaming\.MashCord`) :

```text
%APPDATA%\.MashCord\
├── tokens\               # Tokens de connexion chiffrés (MASHCORD_ENC_V1 / ChaCha20-MAC) + clé locale .vault.key
├── themes\               # Thèmes installés + dossier de dépôt automatique pour vos fichiers .theme.css
├── plugins\              # Dossier de dépôt automatique pour vos plugins (.plugin.js, .mashcord-extension)
├── extensions\           # Extensions Wasm actives isolées par compte et cache du catalogue
├── logs\                 # Journaux de diagnostic bornés (désactivables à tout moment)
└── client.sqlite3        # Base SQLite locale bornée (historique récent, brouillons, préférences)
```

---

## 📊 Performances Mesurées

> **Scénario :** Navigation dans les salons tout en étant connecté à un salon vocal avec partage d'écran à 60 FPS.

| Métrique | Discord Officiel (Electron) | MashCord (Rust + egui/wgpu) | Gain |
| :--- | :---: | :---: | :---: |
| **Mémoire (RAM)** | **1 178,4 Mo** *(7 processus)* | **129,7 Mo** *(processus unique)* | **~9× moins de RAM (-89%)** |
| **Utilisation CPU** | **22,8 %** | **8,1 %** | **~2,8× moins de CPU (-64%)** |

| Salon Vocal & Partage d'Écran | Paramètres & Profil |
| :---: | :---: |
| <img src="docs/screenshots/voice-calls-screenshare.png" alt="Voice Calls & Screen Sharing" width="440" /> | <img src="docs/screenshots/user-settings.png" alt="User Settings" width="440" /> |
| **Administration Serveur** | **Fils de Discussion & Forums** |
| <img src="docs/screenshots/server-settings.png" alt="Server Settings" width="440" /> | <img src="docs/screenshots/threads-forums.png" alt="Threads & Forums" width="440" /> |

---

## 🛠️ Compilation Rapide

Le profil `[profile.release]` de MashCord est configuré pour la compilation incrémentale parallèle (`lto = false`, `codegen-units = 16`, `strip = "symbols"`, `debug = false`).

```sh
# Cloner le dépôt
git clone https://github.com/MyMasha/MashCord.git
cd MashCord

# Lancer en mode développement
cargo run --locked

# Compiler le binaire release optimisé
cargo build --release --locked -p mashcord --no-default-features
```

---

## 📄 Licence

Le code de **MashCord** est distribué sous double licence :
- **MIT License** ([LICENSE-MIT](LICENSE-MIT))
- **Apache License 2.0** ([LICENSE-APACHE](LICENSE-APACHE))

Les licences des bibliothèques tierces, polices embarquées (Inter, Noto Sans) et icônes (Twemoji, Phosphor) sont détaillées dans [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
