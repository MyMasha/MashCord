# MashCord Community Ecosystem — Third-Party Credits & Licenses

> Generated automatically by `extensions/sync_ecosystem.py` on `2026-12-23T16:39:42Z`.
> Total indexed entries: **1073** (**328** offline CSS themes, **745** indexed plugins).

## Important Redistribution & Compatibility Notes

- **Themes (`themes/*.theme.css`)**: CSS stylesheets are fetched from public upstream repositories/APIs, trusted HTTPS `@import` rules are inlined offline (depth ≤ 4, ≤ 512 KiB/file, ≤ 1.5 MiB/theme), and external `url(http...)` values are neutralized so MashCord loads themes strictly offline.
- **Plugins (`index.json` metadata only)**: No upstream JavaScript/TypeScript plugin code is bundled or executed. MashCord only maps compatible plugins honestly to its native Rust `PowerModuleId` modules (`native_module`) or existing sandboxed Wasm packages (`wasm_package`). DOM/Webpack-coupled Discord plugins are clearly marked `web_dom_only`.
- **Licenses**: Entries marked `Unknown (see upstream)` originate from stores whose JSON API omits an SPDX license field (e.g. BetterDiscord Store v3, Equicord Themes API). Verify upstream repository terms before redistributing individual stylesheets.

## Upstream Sources & Counts

| Source | Upstream Endpoint / Repository | Themes | Plugins | Notes / Typical License |
| :--- | :--- | ---: | ---: | :--- |
| **Community Collections** | `catppuccin/discord`, `refact0r/midnight-discord`, `refact0r/system24`, `ClearVision/ClearVision-v7`, `rose-pine/discord`, `Dyzean/Tokyo-Night`, `v-pelaez/discord-theme-gruvbox-material`, `dracula/*`, `zeratax/discord-solarized-theme`, `DiscordStyles/*` | 45 | 0 | Mostly `MIT`, `Apache-2.0`, `Unlicense` |
| **Equicord** | `https://themes.equicord.org/api/themes` + `Equicord/Equicord` (`src/equicordplugins`) | 115 | 210 | Plugins: `GPL-3.0-or-later`; Themes: per-header `@license` |
| **BetterDiscord** | `https://api.betterdiscord.app/v3/store/*` + `mwittrien/BetterDiscordAddons` | 103 | 221 | Store v3 lacks SPDX field; `mwittrien` is `GPL-2.0` |
| **Replugged** | `https://replugged.dev/api/v1/store/*` (themes extracted from `.asar`) | 65 | 112 | Explicit SPDX license per item (mostly `MIT`) |
| **Vencord** | `Vendicated/Vencord` (`src/plugins` + `_core`) | 0 | 174 | `GPL-3.0-or-later` |
| **Shelter** | `SpikeHD/shelter-plugins` | 0 | 28 | `GPL-3.0` |

## Support Breakdown

| Support Tier | Count |
| :--- | ---: |
| `native_module` | 133 |
| `theme_ready` | 328 |
| `web_dom_only` | 612 |

## License Distribution (Themes)

| License | Count |
| :--- | ---: |
| `Unknown (see upstream)` | 196 |
| `MIT` | 94 |
| `AGPL-3.0-or-later` | 13 |
| `GPL-2.0` | 6 |
| `GPL-3.0` | 6 |
| `WTFPL` | 3 |
| `SEE LICENSE IN LICENSE.md` | 2 |
| `CC BY-NC-ND 4.0` | 2 |
| `Apache-2.0` | 1 |
| `Unlicense` | 1 |
| `MIT License` | 1 |
| `UNLICENSED` | 1 |
| `Apache 2.0` | 1 |
| `GPL` | 1 |

## License Distribution (Plugins)

| License | Count |
| :--- | ---: |
| `GPL-3.0-or-later` | 385 |
| `Unknown (see upstream)` | 177 |
| `MIT` | 103 |
| `GPL-2.0` | 44 |
| `GPL-3.0` | 28 |
| `Apache-2.0` | 4 |
| `Unlicensed` | 3 |
| `GPLv3` | 1 |

## Complete Theme Credits

| Theme | Source | Author | License | Vars | Dark/Light |
| :--- | :--- | :--- | :--- | ---: | :---: |
| [Aider](https://github.com/Blade04208/aider) | `betterdiscord` | Blade04208 | `Unknown (see upstream)` | 5 | `-/-` |
| [Alan Walker Theme](https://codeberg.org/LukasVH/bd-themes/src/branch/pages/AlanWalkerTheme/alanWalker.theme.css) | `betterdiscord` | lolpowerluke | `Unknown (see upstream)` | 181 | `D/L` |
| [Alternative Vista](https://betterdiscord.app/theme/1183) | `betterdiscord` | cavw | `Unknown (see upstream)` | 0 | `-/-` |
| [Amethyst](https://github.com/spinfish/amethyst) | `betterdiscord` | Alex | `Unknown (see upstream)` | 0 | `-/-` |
| [AMOLED-Cord](https://github.com/LuckFire/amoled-cord) | `betterdiscord` | LuckFire | `Unknown (see upstream)` | 17 | `-/-` |
| [Azurite](https://github.com/DevEvil99/Azurite-Discord-Theme) | `betterdiscord` | DevEvil | `Unknown (see upstream)` | 15 | `-/-` |
| [BasicBackground](https://github.com/mwittrien/BetterDiscordAddons/tree/master/Themes/BasicBackground/) | `betterdiscord` | DevilBro | `Unknown (see upstream)` | 626 | `D/L` |
| [BasicBackground](https://github.com/mwittrien/BetterDiscordAddons/tree/master/Themes/BasicBackground) | `betterdiscord` | DevilBro | `GPL-2.0` | 625 | `D/L` |
| [BlurpleRecolor](https://github.com/mwittrien/BetterDiscordAddons/tree/master/Themes/BlurpleRecolor) | `betterdiscord` | DevilBro | `GPL-2.0` | 432 | `D/L` |
| [Bubble Theme v2](https://betterdiscord.app/theme/664) | `betterdiscord` | ShadowDevilsAvenged | `Unknown (see upstream)` | 0 | `D/L` |
| [Chillax](https://github.com/warrayquipsome/Chillax) | `betterdiscord` | wq_qt | `Unknown (see upstream)` | 63 | `D/L` |
| [CreArts](https://github.com/Fractyre/CreArts-Discord) | `betterdiscord` | Fractyre | `Unknown (see upstream)` | 0 | `-/-` |
| [CursedCord](https://betterdiscord.app/theme/1511) | `betterdiscord` | cursedelectric | `Unknown (see upstream)` | 19 | `D/L` |
| [Cyan](https://github.com/DaBluLite/Cyan) | `betterdiscord` | DaBluLite | `Unknown (see upstream)` | 19 | `D/L` |
| [Cyberpunk 2077](https://github.com/PatrykBielanin/discord-cyberpunk2077-theme) | `betterdiscord` | bielak | `Unknown (see upstream)` | 13 | `-/-` |
| [Dark+](https://github.com/DevEvil99/DarkPlus-Discord-Theme) | `betterdiscord` | DevEvil | `Unknown (see upstream)` | 11 | `-/-` |
| [DDEX4](https://github.com/Blade04208/ddex4) | `betterdiscord` | Blade04208 | `Unknown (see upstream)` | 0 | `-/-` |
| [Discord 11](https://github.com/zuzumi-f/Discord-11/blob/main/base.css) | `betterdiscord` | zuzumi | `Unknown (see upstream)` | 7 | `-/-` |
| [Discord Dark](https://github.com/SyndiShanX/Discord-Dark) | `betterdiscord` | SyndiShanX | `Unknown (see upstream)` | 58 | `-/-` |
| [Discord Mica](https://github.com/PL7963/Discord-Mica/blob/main/src/main.css) | `betterdiscord` | coolkie | `Unknown (see upstream)` | 20 | `-/-` |
| [Discord Reborn](https://rawcdn.githack.com/squee666/Discord-Themes/refs/heads/master/css/Discord%20Reborn.css) | `betterdiscord` | Izy     | `Unknown (see upstream)` | 15 | `D/L` |
| [Discord+](https://github.com/PlusInsta/discord-plus/tree/master/src) | `betterdiscord` | Insta | `Unknown (see upstream)` | 23 | `D/L` |
| [DiscordNight](https://github.com/KillYoy/DiscordNight/) | `betterdiscord` | KillYoy | `Unknown (see upstream)` | 0 | `-/-` |
| [DiscordRecolor](https://github.com/mwittrien/BetterDiscordAddons/tree/master/Themes/DiscordRecolor) | `betterdiscord` | DevilBro | `GPL-2.0` | 679 | `D/L` |
| [DTM-08](https://github.com/XYZenix/XYZenixThemes/tree/master/DTM-08-V2) | `betterdiscord` | 11pixels | `Unknown (see upstream)` | 0 | `-/-` |
| [DTM-16](https://github.com/XYZenix/XYZenixThemes/blob/master/DTM-16.theme.css) | `betterdiscord` | 11pixels | `Unknown (see upstream)` | 0 | `-/-` |
| [Dyslexia](https://github.com/DiscordStyles/discord-dyslexia/) | `betterdiscord` | Tropical | `Unknown (see upstream)` | 4 | `-/-` |
| [EmojiReplace](https://github.com/mwittrien/BetterDiscordAddons/tree/master/Themes/EmojiReplace) | `betterdiscord` | DevilBro | `GPL-2.0` | 0 | `-/-` |
| [Eris](https://github.com/RockESV/Eris) | `betterdiscord` | Rock#5429 | `Unknown (see upstream)` | 0 | `-/-` |
| [Exponent](https://github.com/Saltssaumure/xp-discord-theme) | `betterdiscord` | Saltssaumure | `AGPL-3.0-or-later` | 28 | `D/L` |
| [EzLight](https://betterdiscord.app/theme/18) | `betterdiscord` | square | `Unknown (see upstream)` | 1 | `-/-` |
| [FVUI](https://github.com/FeoreV/Themes/tree/main/Discord/FVUI) | `betterdiscord` | FeoreV | `Unknown (see upstream)` | 31 | `D/L` |
| [GGO Kirito](https://github.com/VaporousCreeper/BetterDiscord-ThemesAndPlugins/tree/master/Themes/GGO_Kirito) | `betterdiscord` | VaporousCreeper | `Unknown (see upstream)` | 10 | `-/-` |
| [Glass Wave](https://github.com/Elisniper/Glass-Wave) | `betterdiscord` | Elisniper  | `Unknown (see upstream)` | 0 | `-/-` |
| [Gruvbox Sharp](https://github.com/round-panda/gruvbox-sharp) | `betterdiscord` | passthehat | `Unknown (see upstream)` | 256 | `D/-` |
| [GXCord](https://snajperexe.github.io/GXCord/) | `betterdiscord` | snajper.exe | `Unknown (see upstream)` | 8 | `-/-` |
| [kaleidoscope](https://github.com/spinfish/kaleidoscope) | `betterdiscord` | Alex | `Unknown (see upstream)` | 0 | `-/-` |
| [Lande della Discordia](https://github.com/ungiglio/DiscordDiscordia/) | `betterdiscord` | ungiglio | `Unknown (see upstream)` | 15 | `-/-` |
| [Material Blue Discord](https://github.com/Elisniper/MBD) | `betterdiscord` | Elisniper  | `Unknown (see upstream)` | 0 | `-/-` |
| [MaterialDesign](https://github.com/TheCommieAxolotl/BetterDiscord-Stuff/tree/main/MaterialDesign) | `betterdiscord` | The Commie Axolotl | `MIT` | 100 | `D/L` |
| [MaterialDiscord](https://github.com/CapnKitten/BetterDiscord/blob/master/Themes/Material-Discord/css/source.css) | `betterdiscord` | CapnKitten | `Unknown (see upstream)` | 39 | `D/L` |
| [Materialistic](https://betterdiscord.app/theme/172) | `betterdiscord` | BigMeanie | `Unknown (see upstream)` | 42 | `-/-` |
| [MinimalImprovement (With Borders)](https://betterdiscord.app/theme/636) | `betterdiscord` | Juicysteak117 | `Unknown (see upstream)` | 0 | `-/-` |
| [MinimalImprovement (Without Borders)](https://betterdiscord.app/theme/637) | `betterdiscord` | Juicysteak117 | `Unknown (see upstream)` | 0 | `-/-` |
| [MixPack](https://betterdiscord.app/theme/695) | `betterdiscord` | Mixter213 | `Unknown (see upstream)` | 0 | `-/-` |
| [Moon Rabbits Dream About Virtual](https://github.com/zuzumi-f/Moon-Rabbits-Dream-About-Virtual/blob/main/release/tsukino-mito.base.css) | `betterdiscord` | zuzumi | `Unknown (see upstream)` | 31 | `-/-` |
| [Neobrutal](https://github.com/Saltssaumure/neobrutal-discord-theme) | `betterdiscord` | Saltssaumure | `AGPL-3.0-or-later` | 4 | `D/L` |
| [Neptune](https://github.com/DevEvil99/Neptune-Discord-Theme) | `betterdiscord` | DevEvil | `Unknown (see upstream)` | 10 | `-/-` |
| [Neutron](https://github.com/xcruxiex/themes) | `betterdiscord` | cruxie | `Unknown (see upstream)` | 14 | `-/-` |
| [New Akame Ga Kill! Theme](https://betterdiscord.app/theme/659) | `betterdiscord` | ShadowDevilsAvenged | `Unknown (see upstream)` | 0 | `D/L` |
| [New BNHA Theme](https://betterdiscord.app/theme/641) | `betterdiscord` | ShadowDevilsAvenged | `Unknown (see upstream)` | 0 | `D/L` |
| [New Kemono Friends Theme](https://betterdiscord.app/theme/642) | `betterdiscord` | ShadowDevilsAvenged | `Unknown (see upstream)` | 1 | `D/L` |
| [New Rem Theme](https://betterdiscord.app/theme/653) | `betterdiscord` | ShadowDevilsAvenged | `Unknown (see upstream)` | 0 | `D/L` |
| [NieR: Automata - YoRHa Menu UI](https://github.com/AccraZed/YoRHA-UI-BetterDiscord) | `betterdiscord` | accrazed | `Unknown (see upstream)` | 8 | `-/-` |
| [NineX](https://github.com/Saltssaumure/w9x-discord-theme) | `betterdiscord` | Saltssaumure | `AGPL-3.0-or-later` | 14 | `D/L` |
| [Noctis Viola](https://chaseingebritson.github.io/noctis-viola-discord-theme/noctis-viola.css) | `betterdiscord` | Goslopo | `Unknown (see upstream)` | 0 | `-/-` |
| [Nocturnal](https://github.com/xcruxiex/themes) | `betterdiscord` | cruxie | `Unknown (see upstream)` | 23 | `-/-` |
| [Nord](https://github.com/Daggy1234/Nord) | `betterdiscord` | Daggy1234 | `Unknown (see upstream)` | 0 | `-/-` |
| [Nordic](https://github.com/orblazer/discord-nordic) | `betterdiscord` | orblazer | `Unknown (see upstream)` | 417 | `D/L` |
| [NotAnotherAnimeTheme](https://github.com/puckzxz/NotAnotherAnimeTheme) | `betterdiscord` | puckzxz | `Unknown (see upstream)` | 59 | `-/-` |
| [Novum](https://github.com/przemec/Novum) | `betterdiscord` | przemec | `Unknown (see upstream)` | 14 | `-/-` |
| [Nox](https://raw.githubusercontent.com/zerebos/Nox/master/release/Nox.theme.css) | `betterdiscord` | epic1online | `Unknown (see upstream)` | 0 | `-/-` |
| [Ocean](https://github.com/DevEvil99/Ocean-Discord-Theme) | `betterdiscord` | DevEvil | `Unknown (see upstream)` | 11 | `-/-` |
| [Old BNHA Theme Returns](https://betterdiscord.app/theme/714) | `betterdiscord` | ShadowDevilsAvenged | `Unknown (see upstream)` | 1 | `D/L` |
| [Old-Akame_Ga_Kill-Theme](https://betterdiscord.app/theme/713) | `betterdiscord` | ShadowDevilsAvenged | `Unknown (see upstream)` | 0 | `D/L` |
| [OldCord](https://github.com/milbits/oldcord) | `betterdiscord` | milbit | `Unknown (see upstream)` | 3 | `-/-` |
| [OperaGX Theme](https://github.com/L-Ratio/OperaGXTheme) | `betterdiscord` | HawkRatio | `Unknown (see upstream)` | 47 | `-/-` |
| [OSX](https://github.com/TheCommieAxolotl/BetterDiscord-Stuff/tree/main/OSX/) | `betterdiscord` | The Commie Axolotl | `Unknown (see upstream)` | 14 | `D/L` |
| [Pesterchum](https://github.com/MiniDiscordThemes/Pesterchum) | `betterdiscord` | Saltssaumure | `SEE LICENSE IN LICENSE.md` | 4 | `-/-` |
| [piOS](https://github.com/Saltssaumure/pios-discord-theme) | `betterdiscord` | Saltssaumure | `AGPL-3.0-or-later` | 12 | `D/L` |
| [PurpleOnyx](https://github.com/Zacam/BetterDiscord/tree/main/PurpleOnyx) | `betterdiscord` | Zacam | `Unknown (see upstream)` | 51 | `-/-` |
| [Pyrite](https://github.com/LeafyLuigi/discord-themes/tree/master/pyrite) | `betterdiscord` | LeafyLuigi | `Unknown (see upstream)` | 78 | `D/L` |
| [Quiet](https://github.com/squee666/Discord-Themes/blob/master/Themes/Quiet.theme.css) | `betterdiscord` | Izy     | `Unknown (see upstream)` | 35 | `D/L` |
| [RosyNight](https://devevil.com) | `betterdiscord` | DevEvil | `Unknown (see upstream)` | 12 | `-/-` |
| [Rounded Discord](https://github.com/MarkChan0225/RoundedDiscord) | `betterdiscord` | markchan0225 | `Unknown (see upstream)` | 1 | `-/-` |
| [Roundmoled](https://github.com/tiredmala/Roundmoled) | `betterdiscord` | malasangre | `Unknown (see upstream)` | 0 | `-/-` |
| [RoundmoledV2](https://github.com/TheoEwzZer/RoundmoledV2) | `betterdiscord` | Theo EwzZer | `Unknown (see upstream)` | 20 | `D/L` |
| [ServerColumns](https://github.com/mwittrien/BetterDiscordAddons/tree/master/Themes/ServerColumns) | `betterdiscord` | DevilBro | `GPL-2.0` | 10 | `-/-` |
| [SettingsModal](https://github.com/mwittrien/BetterDiscordAddons/tree/master/Themes/SettingsModal) | `betterdiscord` | DevilBro | `GPL-2.0` | 6 | `-/-` |
| [Shine](https://github.com/Blade04208/shine) | `betterdiscord` | Blade04208 | `Unknown (see upstream)` | 5 | `-/-` |
| [Simplify](https://betterdiscord.app/theme/385) | `betterdiscord` | Ashtrath | `Unknown (see upstream)` | 58 | `D/L` |
| [SkeuoCord](https://marda33.github.io/SkeuoCord/updates/SkeuoCordBase.css) | `betterdiscord` | JustCursedRedLuigi | `Unknown (see upstream)` | 57 | `-/-` |
| [Sleekcord](https://github.com/TNT4ME/SleekCord) | `betterdiscord` | tnt4me | `Unknown (see upstream)` | 28 | `-/-` |
| [Spectra](https://github.com/PixelMelt/Spectra) | `betterdiscord` | Pix | `Unknown (see upstream)` | 0 | `-/-` |
| [SpotiCord](https://github.com/Slddev/SpotiCord) | `betterdiscord` | Sappy | `Unknown (see upstream)` | 68 | `D/L` |
| [Spotify Discord](https://github.com/CapnKitten/BetterDiscord/blob/master/Themes/Spotify-Discord/css/source.css) | `betterdiscord` | CapnKitten | `Unknown (see upstream)` | 54 | `-/-` |
| [surCord](https://github.com/SlippingGitty/surCord/) | `betterdiscord` | vozy 🎀 | `Unknown (see upstream)` | 3 | `-/-` |
| [Synthesis](https://github.com/Saltssaumure/synthesis-discord-theme) | `betterdiscord` | Saltssaumure | `AGPL-3.0-or-later` | 17 | `-/-` |
| [T1](https://github.com/Eight-P/BD.8P/tree/master/Themes/T1) | `betterdiscord` | Eight_P | `Unknown (see upstream)` | 32 | `-/-` |
| TheHolyOneZ-Dream | `betterdiscord` | theholyonez | `Unknown (see upstream)` | 274 | `D/-` |
| [Tokyo Night](https://betterdiscord.app/theme/439) | `betterdiscord` | Ashtrath | `Unknown (see upstream)` | 43 | `D/L` |
| [TokyoMidnight](https://snajperexe.github.io/TokyoMidnight/) | `betterdiscord` | snajper.exe | `Unknown (see upstream)` | 51 | `-/-` |
| [Translucence](https://github.com/CapnKitten/BetterDiscord/blob/master/Themes/Translucence/css/source.css) | `betterdiscord` | CapnKitten | `Unknown (see upstream)` | 60 | `D/-` |
| [Tritone](https://github.com/Saltssaumure/ieytd-discord-theme) | `betterdiscord` | Saltssaumure | `AGPL-3.0-or-later` | 3 | `-/-` |
| [UI Refresh Refresh](https://betterdiscord.app/theme/1270) | `betterdiscord` | programmer2514 | `Unknown (see upstream)` | 5 | `-/L` |
| [Ultra](https://github.com/TheCommieAxolotl/BetterDiscord-Stuff/tree/main/Ultra) | `betterdiscord` | The Commie Axolotl | `Unknown (see upstream)` | 38 | `D/-` |
| [Unity](https://github.com/joshuah345/Discord-Stuff/tree/master/Themes/Unity) | `betterdiscord` | Superuser | `Unknown (see upstream)` | 55 | `D/L` |
| [VGUICord](https://github.com/dom1torii/discord16) | `betterdiscord` | .domitori | `Unknown (see upstream)` | 11 | `-/-` |
| [Vibrant Glass (31/10/2023)](https://github.com/Kayno0o/vibrant-glass-theme) | `betterdiscord` | Kaynooo | `Unknown (see upstream)` | 7 | `D/-` |
| [Virtual Boy](https://github.com/Nexus-Themes/Virtual-Boy) | `betterdiscord` | GH0STP4WZ | `Unknown (see upstream)` | 4 | `-/-` |
| [Wildberry](https://github.com/DagCord/Wildberry) | `betterdiscord` | Daggy1234 | `Unknown (see upstream)` | 0 | `-/-` |
| [WizardUI](https://nebulys.eu/themegen) | `betterdiscord` | Nebulys | `Unknown (see upstream)` | 68 | `-/-` |
| [Youtube Nation](https://betterdiscord.app/theme/866) | `betterdiscord` | ShadowDevilsAvenged | `Unknown (see upstream)` | 2 | `D/L` |
| [Catppuccin Frappe](https://github.com/catppuccin/discord) | `community` | Catppuccin | `MIT` | 262 | `D/L` |
| [Catppuccin Latte](https://github.com/catppuccin/discord) | `community` | Catppuccin | `MIT` | 262 | `D/L` |
| [Catppuccin Macchiato](https://github.com/catppuccin/discord) | `community` | Catppuccin | `MIT` | 262 | `D/L` |
| [Catppuccin Mocha](https://github.com/catppuccin/discord) | `community` | Catppuccin | `MIT` | 262 | `D/L` |
| [ClearVision v7](https://github.com/ClearVision/ClearVision-v7) | `community` | ClearVision Team | `Apache-2.0` | 93 | `D/L` |
| [Dark Matter](https://github.com/DiscordStyles/DarkMatter) | `community` | Tropical / DiscordStyles | `MIT` | 478 | `D/L` |
| [Dracula (Vesktop)](https://github.com/dracula/vesktop-discord) | `community` | Dracula Theme | `MIT` | 581 | `D/L` |
| [Dracula Official](https://github.com/dracula/betterdiscord) | `community` | Dracula Theme | `MIT` | 0 | `-/-` |
| [Fluent](https://github.com/DiscordStyles/Fluent) | `community` | DiscordStyles | `MIT` | 115 | `D/L` |
| [Frosted Glass](https://github.com/DiscordStyles/FrostedGlass) | `community` | Gibbu / DiscordStyles | `MIT` | 110 | `D/L` |
| [Gruvbox Material](https://github.com/v-pelaez/discord-theme-gruvbox-material) | `community` | v-pelaez | `MIT` | 88 | `D/-` |
| [Horizontal Server List](https://github.com/DiscordStyles/HorizontalServerList) | `community` | Gibbu / DiscordStyles | `MIT` | 4 | `-/-` |
| [Midnight](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Auto](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Background](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Catppuccin Macchiato](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Catppuccin Mocha](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Default](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Light](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Lilypichu](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Nord](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Rose Pine](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Rose Pine Moon](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Tokyo Night](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [Midnight · Vencord](https://github.com/refact0r/midnight-discord) | `community` | refact0r | `MIT` | 573 | `D/L` |
| [MinimalCord](https://github.com/DiscordStyles/MinimalCord) | `community` | Gibbu / DiscordStyles | `MIT` | 53 | `D/L` |
| [RadialStatus](https://github.com/DiscordStyles/RadialStatus) | `community` | Gibbu / DiscordStyles | `MIT` | 17 | `-/-` |
| [Rosé Pine](https://github.com/rose-pine/discord) | `community` | Rosé Pine | `MIT` | 26 | `D/-` |
| [Rosé Pine Dawn](https://github.com/rose-pine/discord) | `community` | Rosé Pine | `MIT` | 26 | `D/-` |
| [Rosé Pine Moon](https://github.com/rose-pine/discord) | `community` | Rosé Pine | `MIT` | 27 | `D/-` |
| [SimplyDark](https://github.com/DiscordStyles/SimplyDark) | `community` | Gibbu / DiscordStyles | `MIT` | 29 | `-/L` |
| [SoftX](https://github.com/DiscordStyles/SoftX) | `community` | Gibbu / DiscordStyles | `MIT` | 84 | `-/-` |
| [Solarized](https://github.com/zeratax/discord-solarized-theme) | `community` | zeratax | `Unlicense` | 0 | `D/L` |
| [System24](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Auto](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Catppuccin Macchiato](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Catppuccin Mocha](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Everforest](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Light](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Nord](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Rose Pine](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Rose Pine Moon](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Tokyo Night](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [System24 · Vencord](https://github.com/refact0r/system24) | `community` | refact0r | `MIT` | 598 | `D/L` |
| [Tokyo Night](https://github.com/Dyzean/Tokyo-Night) | `community` | Dyzean | `MIT` | 174 | `D/L` |
| [Acrylic Harmony](https://github.com/s-k-y-l-i/discord-themes) | `equicord` | _kokussz_ | `Unknown (see upstream)` | 8 | `-/-` |
| [AcrylicPopups](https://github.com/computer-catt/discord-themes) | `equicord` | [{'github_name': 's-k-y-l-i', 'discord_name': '_kokussz_', 'discord_snowflake': '1063532834805002271'}, {'github_name': 'computer-catt', 'discord_name': 'computing_cat', 'discord_snowflake': '1177484931623026769'}] | `Unknown (see upstream)` | 8 | `D/L` |
| [Alan Walker Theme](https://github.com/lolpowerluke/bd-themes/blob/feddaa798b9405b032be248535786b346dc9e91f/AlanWalkerTheme/alanWalker.theme.css) | `equicord` | lolpowerluke#5364 | `Unknown (see upstream)` | 129 | `D/L` |
| [AMOLED BLUE](https://codeberg.org/daedaevibin/AMOLED_BLUE/raw/branch/main/AMOLED_BLUE.css) | `equicord` | [{'discord_snowflake': '1012501042006605955', 'discord_name': '', 'avatar_url': 'cf969e07ff72053d8fb56ff0e755b120', 'github_name': ''}] | `Unknown (see upstream)` | 573 | `D/L` |
| [AMOLED RED](https://codeberg.org/daedaevibin/AMOLED_RED/raw/branch/main/AMOLED_RED.css) | `equicord` | [{'discord_snowflake': '1012501042006605955', 'discord_name': '', 'avatar_url': 'cf969e07ff72053d8fb56ff0e755b120', 'github_name': ''}] | `Unknown (see upstream)` | 573 | `D/L` |
| [AMOLED-Cord](https://github.com/LuckFire/amoled-cord/blob/c630abd592bbd0da7befa933e8924639777ee47a/clients/amoled-cord.theme.css) | `equicord` | luckfire | `MIT License` | 0 | `-/-` |
| [AnotherEternity](https://github.com/xy-nyxy/AnotherEternity/blob/03a5d9f40ceb95d21d8ca11a8e99a95a9a976ea6/AnotherEternity.theme.css) | `equicord` | nyvw#6415 | `Unknown (see upstream)` | 1 | `-/-` |
| [Azurite](https://github.com/DevEvil99/Azurite-Discord-Theme/blob/b472822e2a44045fbd9a052fc751bdae2d2eb4ca/Azurite.theme.css) | `equicord` | devevil | `Unknown (see upstream)` | 16 | `-/-` |
| [Bartender](https://github.com/AushevAhmad/awesome-css) | `equicord` | aushevahmad | `Unknown (see upstream)` | 1 | `-/-` |
| [BasicBackground](https://github.com/mwittrien/BetterDiscordAddons/blob/0980ed13f5bb68b6f0c43c56ea84caf5d738730b/Themes/BasicBackground/BasicBackground.theme.css) | `equicord` | devilbrother | `Unknown (see upstream)` | 626 | `D/L` |
| [Better SpotifyControls](https://themes.equicord.org/) | `equicord` | vending.machine | `Unknown (see upstream)` | 2 | `-/-` |
| [BotTag Fixer](https://themes.equicord.org/) | `equicord` | wagigaming | `Unknown (see upstream)` | 0 | `-/-` |
| [Calamity](https://www.calamity.wtf) | `equicord` | [{'discord_snowflake': '534810356455964703', 'github_name': 'yuhkix', 'discord_name': '.yuhki'}, {'github_name': 'refact0r', 'discord_name': 'refact0r', 'discord_snowflake': '508863359777505290'}] | `Unknown (see upstream)` | 356 | `D/L` |
| [Channels and Roles Recolor](https://themes.equicord.org/) | `equicord` | krystalskullofficial | `Unknown (see upstream)` | 0 | `-/-` |
| [Chillax](https://github.com/warrayquipsome/Chillax/blob/74bc7dc8d112d438d74a88837e54d7c58a8e1768/chillax.theme.css) | `equicord` | wq_qt | `Unknown (see upstream)` | 51 | `D/L` |
| [ClearVision](https://github.com/ClearVision/ClearVision-v6/blob/8e5a5ee7b7de8deae00c12c684ef18e3565f6b88/ClearVision_v6.theme.css) | `equicord` | night.flower | `Unknown (see upstream)` | 97 | `D/-` |
| [Comfy](https://github.com/Comfy-Themes/Discord/blob/44216d8c253097e575614053724bb8aad12a9a35/betterdiscord/comfy.theme.css) | `equicord` | nyri4 | `Unknown (see upstream)` | 48 | `D/L` |
| [Compact++](https://grzesiek11.stary.pc.pl/files/builds/compactpp/latest/compactpp.theme.css) | `equicord` | Grzesiek11 | `Unknown (see upstream)` | 10 | `-/-` |
| [Couve](https://github.com/NYRI4/Couve/blob/9e2b86bd8632500653d2baeaf419d533f4ac90e6/betterdiscord/couve.theme.css) | `equicord` | nyri4 | `Unknown (see upstream)` | 19 | `D/L` |
| [Cyan](https://github.com/DaBluLite/Cyan/blob/853b594ac1ab10dc38e2eb6624e76e3a2038e4e2/Cyan.theme.css) | `equicord` | dablulite | `Unknown (see upstream)` | 17 | `D/L` |
| [Cyberpunk 2077](https://github.com/PatrykBielanin/discord-cyberpunk2077-theme/blob/d6639e9627cf8eb1ff833134ec3674ac8df8eeaa/cyberpunk2077.theme.css) | `equicord` | bielak | `Unknown (see upstream)` | 13 | `-/-` |
| [Dancing Zero Two](https://github.com/DiscordStyles/FrostedGlass) | `equicord` | bada774 | `Unknown (see upstream)` | 166 | `D/L` |
| [Dapple](https://raw.githubusercontent.com/anthonyf2312/Dapple/refs/heads/main/dist/Dapple.theme.css) | `equicord` | [{'discord_snowflake': '151458868025622528', 'discord_name': '', 'avatar_url': '695ec39bd4a34067eb6eaac34fdb844b', 'github_name': ''}] | `Unknown (see upstream)` | 430 | `D/L` |
| [Dark Neon](https://github.com/B4T3S/DiscordDarkNeon/blob/e13add0383e60c92ffeea5bc9bd8d655da90f0e5/DarkNeon.theme.css) | `equicord` | bates | `Unknown (see upstream)` | 14 | `-/-` |
| [Dark+](https://github.com/DevEvil99/DarkPlus-Discord-Theme/blob/eda3bde6a01a0ca40e4e280b9ef782835c4d4e33/Dark+.theme.css) | `equicord` | devevil | `Unknown (see upstream)` | 11 | `-/-` |
| [Discolored](https://github.com/NYRI4/Discolored/blob/055756f57ed5b488e738617aef00ce8dc9ffffbd/support/discolored.theme.css) | `equicord` | nyri4 | `Unknown (see upstream)` | 0 | `-/-` |
| [Discord 11](https://github.com/zuzumi-f/Discord-11/blob/8b3d51bce60b0383993a9b309255e915e90f28d9/Discord11.theme.css) | `equicord` | ℤ𝕦𝕫𝕦𝕞𝕚 ♡#8711 | `Unknown (see upstream)` | 7 | `-/-` |
| [Discord Dark](https://github.com/SyndiShanX/Discord-Dark/blob/e47f492a6958e7c8cb9557013493fe81851e1aa8/discorddark.theme.css) | `equicord` | syndishanx | `Unknown (see upstream)` | 52 | `-/-` |
| [Discord Mica](https://raw.githubusercontent.com/PL7963/Discord-Mica/refs/heads/main/discord-mica.theme.css) | `equicord` | [{'discord_snowflake': '247181419313496074', 'discord_name': 'coolkie', 'avatar_url': '22035234b04cc7dddfd2ec8dfda123fe', 'github_name': ''}] | `Unknown (see upstream)` | 22 | `-/-` |
| [Discord+](https://github.com/PlusInsta/discord-plus/blob/ecb0c84cf8c43cca7eeec3a4bff31e89ca045b0e/DiscordPlus.theme.css) | `equicord` | Insta#0001 | `Unknown (see upstream)` | 27 | `D/L` |
| [DiscordRecolor](https://github.com/mwittrien/BetterDiscordAddons/blob/affe3ab067e3fa3aea669707aac787b0c544431e/Themes/DiscordRecolor/DiscordRecolor.theme.css) | `equicord` | devilbrother | `Unknown (see upstream)` | 680 | `D/L` |
| [DTM-08](https://github.com/XYZenix/DTM-08/blob/cfd5ccbde97590834daaeeda23a4617240c67696/dtm-08.theme.css) | `equicord` | 11pixels | `Unknown (see upstream)` | 0 | `-/-` |
| [DTM-16](https://github.com/XYZenix/DTM-16/blob/d026521371bc1340b9d16e4e1523f764dec1241b/dtm-16.theme.css) | `equicord` | 11pixels | `Unknown (see upstream)` | 2 | `-/-` |
| [DTM-18](https://github.com/davart154/DTM-18/blob/36b90eb0b47a46b1a11a9e2b6fa776da2edbc91d/dtm-18.theme.css) | `equicord` | dav#8444 | `Unknown (see upstream)` | 0 | `-/-` |
| [Eris](https://github.com/RockESV/Eris/blob/95b6e0d18e754322c61693f84c5bad21170cd119/Eris.theme.css) | `equicord` | Rock#5429 | `Unknown (see upstream)` | 0 | `-/-` |
| [Exponent](https://github.com/Saltssaumure/xp-discord-theme/blob/bccdbdba52d47a51c12c5cf77325f27498337afd/Exponent.theme.css) | `equicord` | saltssaumure | `GPL-3.0` | 24 | `D/L` |
| [EzLight](https://github.com/Inve1951/BetterDiscordStuff/blob/742a6888b2380696bc5a3ae5bf715e99a25e95d4/themes/EzLight.theme.css) | `equicord` | square#3880 | `Unknown (see upstream)` | 1 | `-/-` |
| [Fallout 4 Terminal](https://github.com/B4T3S/Fallout4TerminalTheme/blob/06bddcca1c911714bd253fccdb8b7dcc0343cf80/Fallout4Terminal.theme.css) | `equicord` | bates | `Unknown (see upstream)` | 20 | `-/-` |
| [Float](https://github.com/maenDisease/BetterDiscordStuff/blob/011031df4de0551705541b1fe1419d6db773fae1/Themes/Float/zFloat.theme.css) | `equicord` | gonorrhea2 | `Unknown (see upstream)` | 20 | `-/-` |
| [Fluent](https://github.com/DiscordStyles/Fluent/blob/ad23c29449a43e0b26bc43009cfb4a297921e5cc/Fluent.theme.css) | `equicord` | gibbu | `Unknown (see upstream)` | 115 | `D/L` |
| [Fluent Discord](https://github.com/TakosThings/Fluent-Discord/blob/fe517e983858cc523be2bf3328e6d1aa8013c7ec/Fluent-Discord.theme.css) | `equicord` | Tako#6238 | `Unknown (see upstream)` | 9 | `-/-` |
| [GGO Kirito](https://github.com/VaporousCreeper/BetterDiscord-ThemesAndPlugins/blob/a88029992e91602f7fbeac4017506421712a3836/Themes/GGO_Kirito/GGO_Kirito.theme.css) | `equicord` | VaporousCreeper#9514 | `Unknown (see upstream)` | 13 | `-/-` |
| [GitHub Dark](https://github.com/moistp1ckle/GitHub_Dark/blob/320e4264ee2ed37e2db9d92c7d2877e6683be807/GitHub-Dark.theme.css) | `equicord` | Sango#0090 | `Unknown (see upstream)` | 74 | `D/L` |
| [GitHub Dark Remastered](https://raw.githubusercontent.com/Itz-Hyperz/GitHub_Dark_Remastered/refs/heads/main/GitHub-Dark-Remastered.theme.css) | `equicord` | [{'discord_snowflake': '704094587836301392', 'discord_name': '', 'avatar_url': 'c70ce7ed0185ee023340b2f5ed10e27b', 'github_name': ''}] | `Unknown (see upstream)` | 38 | `D/L` |
| [Hidden Threads](https://themes.equicord.org/) | `equicord` | vortex_chaos. | `Unknown (see upstream)` | 0 | `-/-` |
| [Horizontal Server List](https://github.com/DiscordStyles/HorizontalServerList/blob/36848f7fc196ec7a249aaa2dfea0126cf9e4c6e9/dist/HorizontalServerList.theme.css) | `equicord` | gibbu | `Unknown (see upstream)` | 5 | `-/-` |
| [LilyPichu](https://github.com/NYRI4/LilyPichu/blob/eb669f5f3c0b17da2c53f4d5622a2fabacc94f54/lilypichu.theme.css) | `equicord` | nyri4 | `Unknown (see upstream)` | 34 | `D/L` |
| [Material Blue Discord](https://github.com/Elisniper/MBD/blob/36881aacae8b35cc08ec634b9d6e3b766a56a42f/release/Material Blue Discord.theme.css) | `equicord` | elisniper | `Unknown (see upstream)` | 0 | `-/-` |
| [MaterialDesign](https://github.com/TheCommieAxolotl/BetterDiscord-Stuff/blob/2ac5b8a215e35a4c66777b469da4ce858be49092/MaterialDesign/MaterialDesign.theme.css) | `equicord` | thecommieaxolotl | `MIT` | 100 | `D/L` |
| [MaterialDiscord](https://github.com/CapnKitten/Material-Discord/blob/91959e755bcc4b7c5b62de49b89b377082b075ed/Material-Discord.theme.css) | `equicord` | capnkitten | `Unknown (see upstream)` | 36 | `D/L` |
| [midnight](https://github.com/refact0r/midnight-discord/blob/master/themes/midnight.theme.css) | `equicord` | refact0r | `Unknown (see upstream)` | 570 | `D/L` |
| [MinimalImprovement (With Borders)](https://github.com/Juicysteak117/MinimalImprovement/blob/1e7f3c87a21b924e1c8afc9f2629ff15a4ba5a4f/MinimalImprovement.theme.css) | `equicord` | juicysteak117 | `Unknown (see upstream)` | 1 | `D/L` |
| [MinimalImprovement (Without Borders)](https://github.com/Juicysteak117/MinimalImprovement/blob/143a006d440cadd18cfb25ba0e982a9aadaab172/MinimalImprovementBorderless.theme.css) | `equicord` | juicysteak117 | `Unknown (see upstream)` | 1 | `D/L` |
| [Moon Rabbits Dream About Virtual](https://github.com/zuzumi-f/Moon-Rabbits-Dream-About-Virtual/blob/d2ee2b1dd07ae7510a196e41abccd0a308f7a65c/Moon-Rabbits-Dream-About-Virtual.theme.css) | `equicord` | ℤ𝕦𝕫𝕦𝕞𝕚 ♡#8711 | `Unknown (see upstream)` | 33 | `-/-` |
| [Neon buttons](https://raw.githubusercontent.com/apersonH1/Neon-buttons/refs/heads/main/neonglow.css) | `equicord` | [{'discord_snowflake': '1024063416366792714', 'discord_name': '', 'avatar_url': '05aaa46e6986faee1e563a982152680b', 'github_name': ''}] | `Unknown (see upstream)` | 3 | `-/-` |
| [Neptune](https://github.com/DevEvil99/Neptune-Discord-Theme/blob/c533bc326286767832922d5306cfcfd3b8c41836/Neptune.theme.css) | `equicord` | devevil | `Unknown (see upstream)` | 11 | `-/-` |
| [Neutron](https://github.com/xcruxiex/themes/blob/0b6a016fbfc0a90c8e5cfefe8e5b23f2a0f49ba2/themes-files/neutron.theme.css) | `equicord` | cruxie#7438 | `Unknown (see upstream)` | 14 | `-/-` |
| [New Akame Ga Kill! Theme](https://github.com/ShadowDevilsAvenged/ShadowDevilsAvenged/blob/266d894a24bf828b615a38b62b71cd83c211c18a/My_Theme_Collection/NewAkameGaKill.theme.css) | `equicord` | shadowdevilsavenged | `Unknown (see upstream)` | 0 | `D/L` |
| [New Kemono Friends Theme](https://github.com/ShadowDevilsAvenged/ShadowDevilsAvenged/blob/266d894a24bf828b615a38b62b71cd83c211c18a/My_Theme_Collection/NewKemonoFriends.theme.css) | `equicord` | shadowdevilsavenged | `Unknown (see upstream)` | 1 | `D/L` |
| [New Rem Theme](https://github.com/ShadowDevilsAvenged/ShadowDevilsAvenged/blob/d8e3ee22917dbccbd32581d4488d967e412355b2/My_Theme_Collection/NewRemTheme.theme.css) | `equicord` | shadowdevilsavenged | `Unknown (see upstream)` | 0 | `D/L` |
| [Nexus Remastered](https://themes.equicord.org/) | `equicord` | dablulite | `Unknown (see upstream)` | 7 | `-/-` |
| [NineX](https://github.com/Saltssaumure/w9x-discord-theme/blob/506daca3adae6c31e0e625e105fb9a305e43ea2e/NineX.theme.css) | `equicord` | saltssaumure | `GPL-3.0` | 14 | `D/L` |
| [Nocturnal](https://github.com/xcruxiex/themes/blob/654d77975b55d43fd10195ee192ad53b4f64b301/themes-files/nocturnal.theme.css) | `equicord` | cruxie#7438 | `Unknown (see upstream)` | 21 | `-/-` |
| [Novum](https://github.com/przemec/Novum/blob/0058de25ca9bacb69d8b712c695e353fe7a87aa3/Novum.theme.css) | `equicord` | przemec | `Unknown (see upstream)` | 14 | `-/-` |
| [Nox](https://github.com/rauenzi/Nox/blob/63d9f81733ec9742d71f564061f6e107447b3895/release/Nox.theme.css) | `equicord` | zerebos | `Unknown (see upstream)` | 0 | `-/-` |
| [NSFW icon recolor](https://themes.equicord.org/) | `equicord` | krystalskullofficial | `Unknown (see upstream)` | 0 | `-/-` |
| [Ocean](https://github.com/DevEvil99/Ocean-Discord-Theme/blob/398c4b8fcbada82bf47933623e0b33d6a219a49c/Ocean.theme.css) | `equicord` | devevil | `Unknown (see upstream)` | 12 | `-/-` |
| [OG Discord](https://github.com/XYZenix/DTM-16/blob/d026521371bc1340b9d16e4e1523f764dec1241b/dtm-16.theme.css) | `equicord` | [{'discord_snowflake': '555548634104594477', 'discord_name': '', 'avatar_url': 'f0023bf521aa4c61717af8b13f1c5e2b', 'github_name': ''}] | `Unknown (see upstream)` | 2 | `-/-` |
| [Old BNHA Theme Returns](https://github.com/ShadowDevilsAvenged/ShadowDevilsAvenged/blob/266d894a24bf828b615a38b62b71cd83c211c18a/My_Theme_Collection/Old-BNHA-Theme.theme.css) | `equicord` | shadowdevilsavenged | `Unknown (see upstream)` | 1 | `D/L` |
| [Old-Akame_Ga_Kill-Theme](https://github.com/ShadowDevilsAvenged/ShadowDevilsAvenged/blob/d8e3ee22917dbccbd32581d4488d967e412355b2/My_Theme_Collection/Old-AkameGaKill-Theme.theme.css) | `equicord` | shadowdevilsavenged | `Unknown (see upstream)` | 0 | `D/L` |
| [OperaGX Theme](https://github.com/L-Ratio/OperaGXTheme/blob/6f4804eae872cfff1c779974fd730fc01d4cbf0c/release/OperaGX.theme.css) | `equicord` | hawkratio | `Unknown (see upstream)` | 47 | `-/-` |
| [OSX](https://github.com/TheCommieAxolotl/BetterDiscord-Stuff/blob/c34774e1d37123473abe188720e79a8e78c9ab99/OSX/OSX.theme.css) | `equicord` | thecommieaxolotl | `Unknown (see upstream)` | 14 | `D/L` |
| [Outlook](https://github.com/maenDisease/Outlook/blob/53addc04b070c1f6702558cf67c66fa8b68a71f1/Outlook.theme.css) | `equicord` | gonorrhea2 | `Unknown (see upstream)` | 9 | `-/-` |
| [Pesterchum](https://github.com/MiniDiscordThemes/Pesterchum/blob/ecabebb5d206623386726fad87e9e485dea9f02a/Pesterchum.theme.css) | `equicord` | saltssaumure | `UNLICENSED` | 4 | `-/-` |
| [piOS](https://github.com/Saltssaumure/pios-discord-theme/blob/8f22b8e17c50cf4c0a47a0b734f87c692bf564d8/piOS.theme.css) | `equicord` | saltssaumure | `GPL-3.0` | 12 | `D/L` |
| [Private Channel recolor](https://themes.equicord.org/) | `equicord` | krystalskullofficial | `Unknown (see upstream)` | 0 | `-/-` |
| [Profile Color Fix](https://raw.githubusercontent.com/kvba5/discord-themes/refs/heads/main/profiles-fix.css) | `equicord` | [{'discord_snowflake': '105170831130234880', 'discord_name': 'kb', 'avatar_url': '756b63b5d4312670255465038df56eb6', 'github_name': 'kvba5'}] | `Unknown (see upstream)` | 0 | `-/-` |
| [Purple](https://themes.equicord.org/) | `equicord` | charmfvlz | `Unknown (see upstream)` | 51 | `D/L` |
| [Pyrite](https://github.com/LeafyLuigi/discord-themes/blob/93f35a2387b053caf52bff4eb4c5d030ffd377cd/pyrite/pyrite.theme.css) | `equicord` | Nao Tomori#1166 | `Unknown (see upstream)` | 51 | `D/L` |
| [Quiet](https://github.com/squee666/Discord-Themes/blob/91f1f2b28cff12ab63c722c858fcc29af6f38ce2/Themes/Quiet.theme.css) | `equicord` | izy#2277 | `Unknown (see upstream)` | 5 | `-/-` |
| [RadialStatus](https://github.com/DiscordStyles/RadialStatus/blob/a5301693e9b700e3c1759262b034415384977aa4/dist/RadialStatus.theme.css) | `equicord` | gibbu | `Unknown (see upstream)` | 16 | `-/-` |
| [Rainforest](https://raw.githubusercontent.com/vencordthemer/Rainforest/refs/heads/main/rainy.theme.css) | `equicord` | [{'discord_snowflake': '1082695369680506972', 'discord_name': 'S4M', 'github_name': 'vencordthemer'}] | `Unknown (see upstream)` | 112 | `D/-` |
| [Rounded And Jinx](https://raw.githubusercontent.com/SROff2371/Rounded-And-Jinx/refs/heads/main/Rounded-And-Jinx.theme.css) | `equicord` | [{'discord_snowflake': '1332870689744748567', 'discord_name': '_SR_Off_ ポケモン', 'avatar_url': '9c956da0696350a346530b3deff6f1d0', 'github_name': ''}] | `Unknown (see upstream)` | 57 | `-/-` |
| [Rounded Discord](https://MarkChan0225.github.io/RoundedDiscord/RoundedDiscord.theme.css) | `equicord` | [{'discord_snowflake': '608821416212692993', 'discord_name': '', 'avatar_url': 'df8e91451bb625bdbaae9eb0c4023691', 'github_name': ''}] | `Unknown (see upstream)` | 1 | `-/-` |
| [Ryoku, ink and paper.](https://raw.githubusercontent.com/niqqudim/ryoku-discord/refs/heads/main/theme/ryoku.theme.css) | `equicord` | [{'discord_snowflake': '681210857337913387', 'discord_name': '', 'avatar_url': 'b3902c924b828576486159a283b0818a', 'github_name': ''}] | `Unknown (see upstream)` | 191 | `-/-` |
| [Search as Button](https://themes.equicord.org/) | `equicord` | [{'discord_snowflake': '1063532834805002271', 'discord_name': '_kokussz_', 'github_name': None}, {'discord_snowflake': '106353283480', 'discord_name': 'krystalskullofficial', 'github_name': None}] | `Unknown (see upstream)` | 0 | `-/-` |
| [ServerColumns](https://github.com/mwittrien/BetterDiscordAddons/blob/affe3ab067e3fa3aea669707aac787b0c544431e/Themes/ServerColumns/ServerColumns.theme.css) | `equicord` | devilbrother | `Unknown (see upstream)` | 10 | `-/-` |
| [SettingsModal](https://github.com/mwittrien/BetterDiscordAddons/blob/87d5c052677ea8fa8acff2bf5d1ad2184ef9ea6d/Themes/SettingsModal/SettingsModal.theme.css) | `equicord` | devilbrother | `Unknown (see upstream)` | 6 | `-/-` |
| [ShowBothUser&Status](https://themes.equicord.org/) | `equicord` | krystalskullofficial | `Unknown (see upstream)` | 0 | `-/-` |
| [Simplify](https://github.com/Dyzean/Simplify/blob/a1c9857c00084d4ed5b33166ef92721b5f7c3cfb/simplify.theme.css) | `equicord` | ashtrath | `Unknown (see upstream)` | 58 | `D/L` |
| [SkeuoCord](https://github.com/Marda33/SkeuoCord/blob/9abd7c0d4966c656dfa29df53f71c492ef2640ac/SkeuoCord.theme.css) | `equicord` | JustCursedRedLuigi#3625 | `Unknown (see upstream)` | 6 | `-/-` |
| [Smol](https://gist.github.com/ayuxer/c876a58c910f013106393c20e052ba0d) | `equicord` | ayuxer | `Unknown (see upstream)` | 5 | `-/-` |
| [Smooth Harmony](https://github.com/s-k-y-l-i/discord-themes) | `equicord` | _kokussz_ | `Unknown (see upstream)` | 1 | `-/-` |
| [SoftX](https://github.com/DiscordStyles/SoftX/blob/37bd2d6656d248b50053c5f13378140b7dc00955/SoftX.theme.css) | `equicord` | gibbu | `Unknown (see upstream)` | 85 | `-/-` |
| [Solana](https://github.com/maenDisease/Solana/blob/75336355d99510db44c97876cef5291c74e6dbb3/Solana.theme.css) | `equicord` | gonorrhea2 | `Unknown (see upstream)` | 45 | `-/-` |
| [Solar Iconpack](https://raw.githubusercontent.com/mudrhiod/VencordThemes/main/solar.css) | `equicord` | [{'discord_snowflake': '807170846497570848', 'discord_name': '', 'avatar_url': 'aa87ef80c11253e238496a6d387e4403', 'github_name': ''}] | `Unknown (see upstream)` | 0 | `-/-` |
| [Spectra](https://github.com/PixelMelt/Spectra/blob/b399b39a83f4f2fc60558dbc19ae1640c06519c3/spectra.theme.css) | `equicord` | Pix#7008 | `Unknown (see upstream)` | 0 | `-/-` |
| [SpotiCord](https://github.com/Slddev/SpotiCord/blob/09e130547e5ce14d975f141b68d5af27bbb780b6/SpotiCord.theme.css) | `equicord` | slddev | `Unknown (see upstream)` | 69 | `D/L` |
| [Stage Icon Recolor](https://raw.githubusercontent.com/KrstlSkll69/vc-snippets/main/StageRecolor.css) | `equicord` | krystalskullofficial | `Unknown (see upstream)` | 0 | `-/-` |
| [Steam](https://github.com/maenDisease/Steam/blob/26feb07e521e02b4609943bcf7c8b9e1021e2cd6/Steam.theme.css) | `equicord` | gonorrhea2 | `Unknown (see upstream)` | 6 | `-/-` |
| [surCord](https://github.com/SlippingGittys-Discord-Themes/surCord/blob/c3419728d982daf4409f356fcb7a4d01452e8ab7/surCord.theme.css) | `equicord` | vozy | `Unknown (see upstream)` | 3 | `-/-` |
| [Synthesis](https://github.com/Saltssaumure/synthesis-discord-theme/blob/f9a9d7bd4a5bf613bbe4ed5e32c5ea1cf3ecbc4d/Synthesis.theme.css) | `equicord` | saltssaumure | `GPL-3.0` | 17 | `-/-` |
| [system-24 Catppuccin Macchiato (red)](https://raw.githubusercontent.com/George-1717/system24-catppuccin-macchiato-red/refs/heads/main/theme/flavors/system24-catppuccin-macchiato.theme.css) | `equicord` | [{'discord_snowflake': '508863359777505290', 'discord_name': '', 'avatar_url': '3b8b9b4e2adc28e02f55fcffe0bbe8e5', 'github_name': ''}, {'discord_snowflake': '902693251524485131', 'discord_name': '', 'avatar_url': '283a54fe3e6c76721ab59c2fc3f7a41f', 'github_name': ''}] | `Unknown (see upstream)` | 598 | `D/L` |
| [system24](https://github.com/refact0r/system24) | `equicord` | refact0r | `Unknown (see upstream)` | 598 | `D/L` |
| [T1](https://github.com/Eight-P/BD.8P/blob/2435d92ff76b39420bdb8aad6474c007ffad1fd5/Themes/T1/T1.theme.css) | `equicord` | eight_p | `Unknown (see upstream)` | 14 | `-/-` |
| [Tokyo Night](https://github.com/Dyzean/Tokyo-Night/blob/93e60a52711900a4a4f9cba2faaf6afd705c643c/tokyo-night.theme.css) | `equicord` | ashtrath | `Unknown (see upstream)` | 43 | `D/L` |
| [Translucence](https://github.com/CapnKitten/Translucence/blob/260196b28f20d4cf63c8021ee3254d31afe25f2e/Translucence.theme.css) | `equicord` | capnkitten | `Unknown (see upstream)` | 37 | `-/-` |
| [Tritone](https://github.com/Saltssaumure/ieytd-discord-theme/blob/945570a5bb561017be07f547e7bbd62e9f1facd6/Tritone.theme.css) | `equicord` | saltssaumure | `GPL-3.0` | 3 | `-/-` |
| [Ultra](https://github.com/TheCommieAxolotl/BetterDiscord-Stuff/blob/0cef4643ae6a0ea9cc4914c41d9a42c51295e532/Ultra/Ultra.theme.css) | `equicord` | thecommieaxolotl | `Unknown (see upstream)` | 38 | `D/-` |
| [Unity](https://github.com/joshuah345/Discord-Stuff/blob/3b4843879a804dc7c9130953607e1780e3b8af83/Themes/Unity/Unity.theme.css) | `equicord` | super.user | `Unknown (see upstream)` | 222 | `D/L` |
| [VenTrans](https://github.com/galaxine-senpai/ventrans) | `equicord` | gawaxine.exe | `Unknown (see upstream)` | 26 | `D/L` |
| [Virtual Boy](https://github.com/Riddim-GLiTCH/Virtual-Boy/blob/e64f327132e7c3c4ae447895456bb5f398146f66/virtual-boy.theme.css) | `equicord` | riddim_glitch | `Unknown (see upstream)` | 4 | `-/-` |
| [WizardUI](https://github.com/GoldenLys/WizardUI/blob/ed95168de7f350cbca6ef6e957360e123c4c4d5b/WizardUI.theme.css) | `equicord` | nebulys | `Unknown (see upstream)` | 47 | `-/-` |
| [YoRHa-UI-BetterDiscord](https://github.com/AccraZed/YoRHA-UI-BetterDiscord) | `equicord` | accrazed#2710 | `Unknown (see upstream)` | 8 | `-/-` |
| [Youtube Nation](https://github.com/ShadowDevilsAvenged/ShadowDevilsAvenged/blob/266d894a24bf828b615a38b62b71cd83c211c18a/My_Theme_Collection/Youtube_Nation.theme.css) | `equicord` | shadowdevilsavenged | `Unknown (see upstream)` | 2 | `D/L` |
| [Alt Text Improvements](https://replugged.dev/store/net.saltssaumure.AltTextImprovements) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [AMOLED-Cord](https://replugged.dev/store/dev.LuckFire.AMOLEDCord) | `replugged` | fedeericodl, LuckFire | `MIT` | 17 | `-/-` |
| [Bring Back WackyWebM Epicness](https://replugged.dev/store/dev.oirnoir.bbwwme) | `replugged` | OIRNOIR | `GPL-3.0` | 0 | `-/-` |
| [Bubble Bar](https://replugged.dev/store/dev.LuckFire.BubbleBar) | `replugged` | Saltssaumure, LuckFire | `MIT` | 13 | `-/-` |
| [Catppuccin - Frappe](https://replugged.dev/store/org.mairimashita.Catppuccin.Frappe) | `replugged` | Taken, Saltssaumure, Catppuccin | `MIT` | 229 | `D/L` |
| [Catppuccin - Latte](https://replugged.dev/store/org.mairimashita.Catppuccin.Latte) | `replugged` | Taken, Saltssaumure, Catppuccin | `MIT` | 229 | `D/L` |
| [Catppuccin - Macchiato](https://replugged.dev/store/org.mairimashita.Catppuccin.Macchiato) | `replugged` | Taken, Saltssaumure, Catppuccin | `MIT` | 229 | `D/L` |
| [Catppuccin - Mocha](https://replugged.dev/store/org.mairimashita.Catppuccin.Mocha) | `replugged` | Taken, Saltssaumure, Catppuccin | `MIT` | 229 | `D/L` |
| [Channel List Width](https://replugged.dev/store/net.saltssaumure.ChannelListWidth) | `replugged` | Saltssaumure | `MIT` | 2 | `-/-` |
| [ClearVision v6](https://replugged.dev/store/com.clearvision.v6) | `replugged` | The ClearVision Team | `Apache 2.0` | 78 | `-/-` |
| [Comfy](https://replugged.dev/store/nyria.comfy) | `replugged` | Nyria | `WTFPL` | 48 | `D/L` |
| [Compact Discord](https://replugged.dev/store/dev.albertp.CompactDiscord) | `replugged` | asportnoy | `MIT` | 0 | `D/L` |
| [Couve](https://replugged.dev/store/nyria.couve) | `replugged` | A user#8169, Nyria#3863 | `MIT` | 19 | `D/L` |
| [CRT](https://replugged.dev/store/net.saltssaumure.CRT) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [Demonstration](https://replugged.dev/store/net.saltssaumure.Demonstration) | `replugged` | Saltssaumure | `MIT` | 7 | `-/-` |
| [Dis-Cons](https://replugged.dev/store/btw.bitslayn.discordicons) | `replugged` | Bitslayn | `MIT` | 0 | `-/-` |
| [Discolored](https://replugged.dev/store/nyria.discolored) | `replugged` | Nyria, Snapperito | `WTFPL` | 0 | `D/L` |
| [Discord Elysium](https://replugged.dev/store/net.saltssaumure.Elysium) | `replugged` | Saltssaumure | `AGPL-3.0-or-later` | 18 | `-/-` |
| [Discord Reimagined](https://replugged.dev/store/net.saltssaumure.DiscordReimagined) | `replugged` | Saltssaumure | `MIT` | 10 | `-/-` |
| [Dracula](https://replugged.dev/store/com.draculatheme.dracula-replugged) | `replugged` | Dracula | `MIT` | 0 | `-/-` |
| [Efficient Settings](https://replugged.dev/store/net.saltssaumure.EfficientSettings) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [EmojiPicker](https://replugged.dev/store/dev.obscure.EmojiPicker) | `replugged` | obscure | `MIT` | 2 | `-/-` |
| [Espresso](https://replugged.dev/store/net.saltssaumure.Espresso) | `replugged` | Saltssaumure, vozer 🎀 | `MIT` | 19 | `D/L` |
| [Exponent](https://replugged.dev/store/net.saltssaumure.Exponent) | `replugged` | Saltssaumure | `AGPL-3.0-or-later` | 51 | `D/L` |
| [Fabled](https://replugged.dev/store/dev.Teltta.FabledTheme) | `replugged` | Teltta | `MIT` | 35 | `D/L` |
| [Flashcord for Low-End Systems (LPM)](https://replugged.dev/store/com.sirio-network.Flashcord-LPM) | `replugged` | SiriusBYT | `CC BY-NC-ND 4.0` | 95 | `D/L` |
| [Flashcord Zoom](https://replugged.dev/store/com.sirio-network.flashcord-zoom) | `replugged` | SiriusBYT | `CC BY-NC-ND 4.0` | 0 | `-/-` |
| [Forum Improvements](https://replugged.dev/store/net.saltssaumure.ForumImprovements) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [Github Dark](https://replugged.dev/store/eu.shadygoat.GithubDark) | `replugged` | Lucy Dryaeva | `MIT` | 25 | `D/L` |
| [Image Link](https://replugged.dev/store/net.saltssaumure.ImageLink) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [Inline Status](https://replugged.dev/store/btw.bitslayn.inlineStatus) | `replugged` | Bitslayn | `MIT` | 0 | `-/-` |
| [Legacy Chatty](https://replugged.dev/store/net.saltssaumure.LegacyChatty) | `replugged` | Saltssaumure, Light, Alex | `MIT` | 9 | `D/-` |
| [LilyPichu](https://replugged.dev/store/nyria.lilypichu) | `replugged` | Nyria | `WTFPL` | 34 | `D/L` |
| [Message Bar Grey Emoji](https://replugged.dev/store/net.saltssaumure.MessageBarGreyEmoji) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [Minimal Authorised Apps](https://replugged.dev/store/net.saltssaumure.MinimalAuthApps) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [Minimal Searchbar](https://replugged.dev/store/net.saltssaumure.MinimalSearchbar) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [MinimalAddonCards](https://replugged.dev/store/net.saltssaumure.MinimalAddonCards) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [Mod Title](https://replugged.dev/store/net.saltssaumure.ModTitle) | `replugged` | Saltssaumure | `MIT` | 1 | `-/-` |
| [Mode Indicator](https://replugged.dev/store/net.saltssaumure.ModeIndicator) | `replugged` | Saltssaumure | `MIT` | 1 | `D/L` |
| [Modern Indicators](https://replugged.dev/store/dev.LuckFire.ModernIndicators) | `replugged` | Saltssaumure, LuckFire | `MIT` | 20 | `D/L` |
| [Neobrutal](https://replugged.dev/store/net.saltssaumure.Neobrutal) | `replugged` | Saltssaumure | `AGPL-3.0-or-later` | 97 | `D/L` |
| [NineX](https://replugged.dev/store/net.saltssaumure.NineX) | `replugged` | Saltssaumure | `AGPL-3.0-or-later` | 123 | `D/L` |
| [No Titlebar](https://replugged.dev/store/com.kckarnige.classicTitlebar) | `replugged` | KiCK | `MIT` | 4 | `-/-` |
| [Oneko Animation](https://replugged.dev/store/dev.oirnoir.onekoanimation) | `replugged` | OIRNOIR | `GPL` | 0 | `-/-` |
| [Pesterchum](https://replugged.dev/store/net.saltssaumure.Pesterchum) | `replugged` | Saltssaumure, luminaryFlowers, winterClover | `SEE LICENSE IN LICENSE.md` | 19 | `D/L` |
| [piOS](https://replugged.dev/store/net.saltssaumure.piOS) | `replugged` | Saltssaumure | `AGPL-3.0-or-later` | 123 | `D/L` |
| [Privacy Screen](https://replugged.dev/store/net.saltssaumure.PrivacyScreen) | `replugged` | Saltssaumure | `MIT` | 4 | `-/-` |
| [Profile Banner Height](https://replugged.dev/store/net.saltssaumure.ProfileBannerHeight) | `replugged` | Saltssaumure | `MIT` | 7 | `-/-` |
| [Revert Profiles](https://replugged.dev/store/btw.bitslayn.revertProfiles) | `replugged` | Bitslayn | `MIT` | 0 | `-/-` |
| [Revert Rebrand](https://replugged.dev/store/dev.replugged.RevertRebrand) | `replugged` | Snare-Hawk | `MIT` | 4 | `-/-` |
| [Role Tint](https://replugged.dev/store/net.saltssaumure.RoleTint) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [RoundedDiscord](https://replugged.dev/store/dev.markchan0225.RounedDiscord) | `replugged` | MarkChan0225 | `MIT` | 1 | `-/-` |
| [Server List Scrollbar](https://replugged.dev/store/com.kckarnige.serverlistscrollbar) | `replugged` | KiCK | `MIT` | 0 | `-/-` |
| [SettingsAsOverlay](https://replugged.dev/store/net.saltssaumure.SettingsAsOverlay) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [Show Original Link](https://replugged.dev/store/net.saltssaumure.ShowOriginalLink) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
| [Split Message Bars](https://replugged.dev/store/net.saltssaumure.SplitMessageBars) | `replugged` | Saltssaumure | `MIT` | 2 | `-/-` |
| [SpotiCord](https://replugged.dev/store/gq.sappy.SpotiCord) | `replugged` | Sappy | `MIT` | 93 | `D/L` |
| [Squared](https://replugged.dev/store/net.saltssaumure.Squared) | `replugged` | Saltssaumure | `MIT` | 22 | `D/L` |
| [Supabase Amoled](https://replugged.dev/store/dev.censoredosu.supabase-amoled) | `replugged` | censoredosu | `MIT` | 41 | `D/-` |
| [Supabase theme](https://replugged.dev/store/dev.fooooooooooooooo.supabase) | `replugged` | fooooooooooooooo | `MIT` | 50 | `D/-` |
| [Synthesis](https://replugged.dev/store/net.saltssaumure.Synthesis) | `replugged` | Saltssaumure | `AGPL-3.0-or-later` | 128 | `D/L` |
| [SystemColor](https://replugged.dev/store/net.saltssaumure.SystemColor) | `replugged` | Saltssaumure | `MIT` | 389 | `D/L` |
| [TransparentCord](https://replugged.dev/store/dev.jj.transparent) | `replugged` | JJ | `MIT` | 14 | `D/L` |
| [Tritone](https://replugged.dev/store/net.saltssaumure.Tritone) | `replugged` | Saltssaumure | `AGPL-3.0-or-later` | 42 | `D/L` |
| [Unread Shake](https://replugged.dev/store/net.saltssaumure.UnreadShake) | `replugged` | Saltssaumure | `MIT` | 0 | `-/-` |
