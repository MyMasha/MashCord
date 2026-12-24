#!/usr/bin/env python3
"""Standalone, idempotent, polite ecosystem sync tool for MashCord.

Fetches public theme collections and plugin indexes from verified upstream
Discord client-mod ecosystems (Equicord, BetterDiscord Store v3 +
mwittrien/BetterDiscordAddons, Replugged Store v1, Vencord, Shelter, and
major multi-mod GitHub theme repositories), inlines trusted HTTPS `@import`
rules offline, neutralizes remote `url(http...)` values for MashCord's
strictly offline CSS loader, and emits:

  - <out>/index.json
  - <out>/themes/*.theme.css
  - <out>/THIRD_PARTY_COMMUNITY.md

Zero third-party Python dependencies (stdlib only).
"""

from __future__ import annotations

import argparse
import base64
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor, as_completed
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import ssl
import struct
import sys
import tempfile
import threading
import time
from typing import Any
from http.client import InvalidURL
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urljoin, urlparse, urlunparse
from urllib.request import Request, urlopen

# ---------------------------------------------------------------------------
# Constants & limits
# ---------------------------------------------------------------------------

USER_AGENT = "MashCord-Ecosystem-Sync/1.0 (+https://github.com/MyMasha/MashCord)"

MAX_REMOTE_BYTES = 8 * 1024 * 1024       # 8 MiB max for API JSON / ASAR payloads
MAX_SINGLE_CSS_BYTES = 512 * 1024        # 512 KiB max per fetched CSS file
MAX_TOTAL_CSS_BYTES = 1536 * 1024        # 1.5 MiB max total inlined CSS per theme
MAX_IMPORT_DEPTH = 4                     # Max nested @import recursion depth
MAX_IMPORTS_PER_THEME = 24               # Safety cap against import explosion
MAX_PLUGIN_RAW_BYTES = 128 * 1024        # Bounded read for plugin metadata snippets

TRUSTED_IMPORT_HOSTS: frozenset[str] = frozenset(
    {
        "raw.githubusercontent.com",
        "cdn.jsdelivr.net",
        "betterdiscord.app",
        "themes.equicord.org",
        "discordstyles.github.io",
        "refact0r.github.io",
        "catppuccin.github.io",
        "clearvision.github.io",
        "mwittrien.github.io",
        "bdeditor.dev",
    }
)

FONT_SKIP_HOSTS: frozenset[str] = frozenset(
    {
        "fonts.googleapis.com",
        "fonts.gstatic.com",
    }
)

# All 116 native MashCord PowerModuleId keys (104 existing + 12 new).
VALID_NATIVE_MODULE_KEYS: frozenset[str] = frozenset(
    {
        # Appearance (27)
        "no_typing_animation",
        "no_profile_themes",
        "always_expand_roles",
        "reduced_motion",
        "minimal_mode",
        "voice_mode",
        "server_columns",
        "role_dot",
        "better_role_dot",
        "role_color_everywhere",
        "show_me_your_name",
        "mention_avatars",
        "user_messages_pronouns",
        "show_badges_in_chat",
        "staff_tag",
        "status_everywhere",
        "platform_indicators",
        "irc_colors",
        "banners_everywhere",
        "force_owner_crown",
        "show_timeout_duration",
        "typing_indicator_channels",
        "colored_typing",
        "clan_tags_in_chat",
        "always_animate",
        "shiki_line_numbers",
        "custom_timestamps",
        # Privacy (13)
        "one_ping_per_dm",
        "hide_profile_notes",
        "silent_typing",
        "clear_urls",
        "anonymise_file_names",
        "blur_nsfw",
        "hide_media",
        "disable_cameras",
        "disable_call_idle",
        "auto_dnd_while_playing",
        "streamer_mode",
        "streamer_mode_on_stream",
        "mention_everyone_warning",
        # Inspection (7)
        "developer_mode",
        "view_raw",
        "permissions_viewer",
        "server_info",
        "detailed_server_tooltips",
        "full_member_count",
        "creation_date",
        # Messaging (23)
        "double_click_reply_edit",
        "message_logger",
        "message_logger_persist",
        "silent_message_toggle",
        "permanent_char_counter",
        "split_large_messages",
        "message_burst",
        "auto_unindent",
        "text_replace",
        "preview_message",
        "no_reply_mention",
        "quick_reply",
        "no_delete_safety",
        "quick_mention",
        "reply_timestamp",
        "pin_icon",
        "show_all_message_buttons",
        "reveal_all_spoilers",
        "message_latency",
        "unsuppress_embeds",
        "keyword_notify",
        "translate_inline",
        "message_link_embeds",
        # Navigation (10)
        "no_pending_count",
        "channel_tabs",
        "better_folders",
        "read_all_notifications_button",
        "unread_badges_redux",
        "server_list_indicators",
        "keep_current_channel",
        "jump_to_top",
        "server_search",
        "dual_chat",
        # Social (10)
        "mutual_group_dms",
        "relationship_notifier",
        "always_expand_profiles",
        "friend_notifications",
        "stream_notifications",
        "last_message_date",
        "mutual_servers_in_tooltip",
        "game_activity_toggle",
        "who_reacted",
        "custom_rpc_native",
        # Voice (6)
        "open_streams_in_popout",
        "volume_booster",
        "voice_chat_double_click",
        "voice_channel_log",
        "whos_watching",
        "full_vc_pfp",
        # Media (8)
        "bigger_stream_preview",
        "spotify_controls",
        "image_zoom",
        "no_mosaic",
        "view_icons",
        "media_playback_speed",
        "better_audio_player",
        "fake_nitro_extended",
        # 12 new native modules
        "voice_watcher",
        "follow_user",
        "call_timer",
        "user_voice_show",
        "voice_join_leave_notify",
        "show_hidden_channels",
        "pin_dms",
        "copy_user_url",
        "send_timestamps",
        "normalize_message_links",
        "copy_file_contents",
        "reverse_image_search",
    }
)
assert len(VALID_NATIVE_MODULE_KEYS) == 116, f"Expected 116 keys, got {len(VALID_NATIVE_MODULE_KEYS)}"

# Existing Wasm plugin packages verified in extensions/catalog.json.
VALID_EXISTING_WASM_PACKAGES: frozenset[str] = frozenset(
    {
        "api-proxy",
        "custom-rpc",
        "external-search-tools",
        "message-delete-protector",
        "offline-composer-tools",
        "text-commands",
        "view-raw-message",
    }
)

# Normalized upstream plugin name (lowercase alnum only) -> native PowerModuleId key
NATIVE_PLUGIN_ALIASES: dict[str, str] = {
    # Appearance & indicators
    "notypinganimation": "no_typing_animation",
    "statictypingindicator": "no_typing_animation",
    "noprofilethemes": "no_profile_themes",
    "plainprofiles": "no_profile_themes",
    "alwaysexpandroles": "always_expand_roles",
    "expandedroles": "always_expand_roles",
    "minimalmode": "minimal_mode",
    "voicemode": "voice_mode",
    "servercolumns": "server_columns",
    "roledot": "role_dot",
    "betterroledot": "better_role_dot",
    "rolecoloreverywhere": "role_color_everywhere",
    "coloredrole": "role_color_everywhere",
    "showmeyourname": "show_me_your_name",
    "showusername": "show_me_your_name",
    "mentionavatars": "mention_avatars",
    "usermessagespronouns": "user_messages_pronouns",
    "pronoundb": "user_messages_pronouns",
    "showbadgesinchat": "show_badges_in_chat",
    "chatbadges": "show_badges_in_chat",
    "stafftag": "staff_tag",
    "statuseverywhere": "status_everywhere",
    "platformindicators": "platform_indicators",
    "showuserplatforms": "platform_indicators",
    "irccolors": "irc_colors",
    "bannerseverywhere": "banners_everywhere",
    "forceownercrown": "force_owner_crown",
    "showtimeoutduration": "show_timeout_duration",
    "typingindicator": "typing_indicator_channels",
    "typingindicatorchannels": "typing_indicator_channels",
    "typingindicators": "typing_indicator_channels",
    "coloredtyping": "colored_typing",
    "clantagsinchat": "clan_tags_in_chat",
    "alwaysanimate": "always_animate",
    "shiki": "shiki_line_numbers",
    "shikicodeblocks": "shiki_line_numbers",
    "shikilinenumbers": "shiki_line_numbers",
    "customtimestamps": "custom_timestamps",
    "reducedmotion": "reduced_motion",
    # Privacy
    "onepingperdm": "one_ping_per_dm",
    "hideprofilenotes": "hide_profile_notes",
    "silenttyping": "silent_typing",
    "ghosttyping": "silent_typing",
    "clearurls": "clear_urls",
    "cleanurls": "clear_urls",
    "anonymisefilenames": "anonymise_file_names",
    "anonymizefilenames": "anonymise_file_names",
    "blurnsfw": "blur_nsfw",
    "hidemedia": "hide_media",
    "hideattachments": "hide_media",
    "disablecameras": "disable_cameras",
    "disablecallidle": "disable_call_idle",
    "autodndwhileplaying": "auto_dnd_while_playing",
    "streamermode": "streamer_mode",
    "streamermodeonstream": "streamer_mode_on_stream",
    "mentioneveryonewarning": "mention_everyone_warning",
    "confirmeveryone": "mention_everyone_warning",
    # Inspection
    "developermode": "developer_mode",
    "viewraw": "view_raw",
    "viewrawmessage": "view_raw",
    "permissionsviewer": "permissions_viewer",
    "permissionviewer": "permissions_viewer",
    "serverinfo": "server_info",
    "guildinfo": "server_info",
    "detailedservertooltips": "detailed_server_tooltips",
    "servercounter": "detailed_server_tooltips",
    "fullmembercount": "full_member_count",
    "membercount": "full_member_count",
    "creationdate": "creation_date",
    "creationdates": "creation_date",
    "joinedatdate": "creation_date",
    # Messaging
    "doubleclickreplyedit": "double_click_reply_edit",
    "doubleclicktoedit": "double_click_reply_edit",
    "messagelogger": "message_logger",
    "messageloggerv2": "message_logger",
    "messageloggerenhanced": "message_logger_persist",
    "messageloggerpersist": "message_logger_persist",
    "silentmessagetoggle": "silent_message_toggle",
    "silentmessages": "silent_message_toggle",
    "charcounter": "permanent_char_counter",
    "permanentcharcounter": "permanent_char_counter",
    "charactercounter": "permanent_char_counter",
    "splitlargemessages": "split_large_messages",
    "splitmessages": "split_large_messages",
    "messageburst": "message_burst",
    "autounindent": "auto_unindent",
    "textreplace": "text_replace",
    "previewmessage": "preview_message",
    "noreplymention": "no_reply_mention",
    "quickreply": "quick_reply",
    "nodeletesafety": "no_delete_safety",
    "nodeleteconfirm": "no_delete_safety",
    "quickmention": "quick_mention",
    "replytimestamp": "reply_timestamp",
    "pinicon": "pin_icon",
    "showallmessagebuttons": "show_all_message_buttons",
    "revealallspoilers": "reveal_all_spoilers",
    "messagelatency": "message_latency",
    "unsuppressembeds": "unsuppress_embeds",
    "keywordnotify": "keyword_notify",
    "keywordtracker": "keyword_notify",
    "translate": "translate_inline",
    "translateinline": "translate_inline",
    "translatemessages": "translate_inline",
    "translator": "translate_inline",
    "messagelinkembeds": "message_link_embeds",
    "messagelinkpreview": "message_link_embeds",
    "normalizemessagelinks": "normalize_message_links",
    "sendtimestamps": "send_timestamps",
    "copyfilecontents": "copy_file_contents",
    # Navigation
    "nopendingcount": "no_pending_count",
    "channeltabs": "channel_tabs",
    "betterfolders": "better_folders",
    "readallnotificationsbutton": "read_all_notifications_button",
    "readallnotifications": "read_all_notifications_button",
    "unreadbadgesredux": "unread_badges_redux",
    "unreadcountbadges": "unread_badges_redux",
    "serverlistindicators": "server_list_indicators",
    "keepcurrentchannel": "keep_current_channel",
    "jumptotop": "jump_to_top",
    "serversearch": "server_search",
    "guildsearch": "server_search",
    "dualchat": "dual_chat",
    "splitchat": "dual_chat",
    "showhiddenchannels": "show_hidden_channels",
    "showhiddenchannelsplus": "show_hidden_channels",
    "hiddenchannels": "show_hidden_channels",
    "pindms": "pin_dms",
    "pinneddms": "pin_dms",
    # Social
    "mutualgroupdms": "mutual_group_dms",
    "relationshipnotifier": "relationship_notifier",
    "alwaysexpandprofiles": "always_expand_profiles",
    "friendnotifications": "friend_notifications",
    "streamnotifications": "stream_notifications",
    "lastmessagedate": "last_message_date",
    "mutualserversintooltip": "mutual_servers_in_tooltip",
    "gameactivitytoggle": "game_activity_toggle",
    "whoreacted": "who_reacted",
    "customrpc": "custom_rpc_native",
    "customrpcnative": "custom_rpc_native",
    "copyuserurl": "copy_user_url",
    "copyuserurls": "copy_user_url",
    "copyprofileurl": "copy_user_url",
    # Voice
    "openstreamsinpopout": "open_streams_in_popout",
    "volumebooster": "volume_booster",
    "voicechatdoubleclick": "voice_chat_double_click",
    "doubleclickvoicechannels": "voice_chat_double_click",
    "voicechannellog": "voice_channel_log",
    "voicechannellogger": "voice_channel_log",
    "whoswatching": "whos_watching",
    "fullvcpfp": "full_vc_pfp",
    "voicewatcher": "voice_watcher",
    "followuser": "follow_user",
    "calltimer": "call_timer",
    "uservoiceshow": "user_voice_show",
    "finduserinvcs": "user_voice_show",
    "voicejoinleavenotify": "voice_join_leave_notify",
    "voiceevents": "voice_join_leave_notify",
    # Media
    "biggerstreampreview": "bigger_stream_preview",
    "spotifycontrols": "spotify_controls",
    "imagezoom": "image_zoom",
    "nomosaic": "no_mosaic",
    "viewicons": "view_icons",
    "showuseravatars": "view_icons",
    "mediaplaybackspeed": "media_playback_speed",
    "betteraudioplayer": "better_audio_player",
    "fakenitro": "fake_nitro_extended",
    "fakenitroextended": "fake_nitro_extended",
    "reverseimagesearch": "reverse_image_search",
    "imagesearch": "reverse_image_search",
}

for _k, _v in NATIVE_PLUGIN_ALIASES.items():
    assert _v in VALID_NATIVE_MODULE_KEYS, f"Invalid native module alias {_k} -> {_v}"

# Only genuine matches against the 7 existing MashCord Wasm catalog plugins.
WASM_PLUGIN_ALIASES: dict[str, str] = {
    "apiproxy": "api-proxy",
    "externalsearchtools": "external-search-tools",
    "messagedeleteprotector": "message-delete-protector",
    "antidelete": "message-delete-protector",
    "offlinecomposertools": "offline-composer-tools",
    "textcommands": "text-commands",
    "quicksnippets": "text-commands",
    "snippets": "text-commands",
    "texttags": "text-commands",
    "macro": "text-commands",
    "macros": "text-commands",
}
for _k, _v in WASM_PLUGIN_ALIASES.items():
    assert _v in VALID_EXISTING_WASM_PACKAGES, f"Invalid wasm package alias {_k} -> {_v}"

# Flagship multi-mod theme collections (all verified raw GitHub paths & licenses)
COMMUNITY_THEME_SPECS: list[dict[str, str]] = [
    # Catppuccin (MIT)
    *[
        {
            "slug": f"catppuccin-{flavor}",
            "name": f"Catppuccin {flavor.title()}",
            "author": "Catppuccin",
            "license": "MIT",
            "homepage": "https://github.com/catppuccin/discord",
            "url": f"https://raw.githubusercontent.com/catppuccin/discord/main/themes/{flavor}.theme.css",
            "description": f"Soothing pastel theme for Discord ({flavor.title()} flavor).",
            "tags": "catppuccin,pastel,collection",
        }
        for flavor in ("frappe", "latte", "macchiato", "mocha")
    ],
    # Midnight (MIT)
    {
        "slug": "midnight",
        "name": "Midnight",
        "author": "refact0r",
        "license": "MIT",
        "homepage": "https://github.com/refact0r/midnight-discord",
        "url": "https://raw.githubusercontent.com/refact0r/midnight-discord/master/themes/midnight.theme.css",
        "description": "A dark, customizable Discord theme.",
        "tags": "midnight,dark,collection",
    },
    *[
        {
            "slug": f"midnight-{flavor}",
            "name": f"Midnight · {flavor.replace('-', ' ').title()}",
            "author": "refact0r",
            "license": "MIT",
            "homepage": "https://github.com/refact0r/midnight-discord",
            "url": f"https://raw.githubusercontent.com/refact0r/midnight-discord/master/themes/flavors/midnight-{flavor}.theme.css",
            "description": f"Midnight Discord theme — {flavor.replace('-', ' ').title()} flavor.",
            "tags": f"midnight,{flavor},collection",
        }
        for flavor in (
            "auto",
            "background",
            "catppuccin-macchiato",
            "catppuccin-mocha",
            "default",
            "light",
            "lilypichu",
            "nord",
            "rose-pine",
            "rose-pine-moon",
            "tokyo-night",
            "vencord",
        )
    ],
    # System24 (MIT)
    {
        "slug": "system24",
        "name": "System24",
        "author": "refact0r",
        "license": "MIT",
        "homepage": "https://github.com/refact0r/system24",
        "url": "https://raw.githubusercontent.com/refact0r/system24/main/theme/system24.theme.css",
        "description": "A tui-style Discord theme.",
        "tags": "system24,tui,collection",
    },
    *[
        {
            "slug": f"system24-{flavor}",
            "name": f"System24 · {flavor.replace('-', ' ').title()}",
            "author": "refact0r",
            "license": "MIT",
            "homepage": "https://github.com/refact0r/system24",
            "url": f"https://raw.githubusercontent.com/refact0r/system24/main/theme/flavors/system24-{flavor}.theme.css",
            "description": f"System24 tui-style Discord theme — {flavor.replace('-', ' ').title()} flavor.",
            "tags": f"system24,tui,{flavor},collection",
        }
        for flavor in (
            "auto",
            "catppuccin-macchiato",
            "catppuccin-mocha",
            "everforest",
            "light",
            "nord",
            "rose-pine",
            "rose-pine-moon",
            "tokyo-night",
            "vencord",
        )
    ],
    # ClearVision v7 (Apache-2.0)
    {
        "slug": "clearvision-v7",
        "name": "ClearVision v7",
        "author": "ClearVision Team",
        "license": "Apache-2.0",
        "homepage": "https://github.com/ClearVision/ClearVision-v7",
        "url": "https://raw.githubusercontent.com/ClearVision/ClearVision-v7/master/ClearVision-v7-BetterDiscord.theme.css",
        "description": "Highly customizable theme for BetterDiscord/Vencord/Equicord.",
        "tags": "clearvision,glass,dark",
    },
    # Rosé Pine (MIT)
    *[
        {
            "slug": f"rose-pine-{variant}" if variant != "rose-pine" else "rose-pine",
            "name": "Rosé Pine" if variant == "rose-pine" else f"Rosé Pine {variant.replace('rose-pine-', '').title()}",
            "author": "Rosé Pine",
            "license": "MIT",
            "homepage": "https://github.com/rose-pine/discord",
            "url": f"https://raw.githubusercontent.com/rose-pine/discord/main/dist/{variant}.css",
            "description": f"All natural pine, faux fur and a bit of soho vibes ({variant}).",
            "tags": "rose-pine,pastel,collection",
        }
        for variant in ("rose-pine", "rose-pine-moon", "rose-pine-dawn")
    ],
    # Tokyo Night (MIT)
    {
        "slug": "tokyo-night",
        "name": "Tokyo Night",
        "author": "Dyzean",
        "license": "MIT",
        "homepage": "https://github.com/Dyzean/Tokyo-Night",
        "url": "https://raw.githubusercontent.com/Dyzean/Tokyo-Night/main/themes/tokyo-night.theme.css",
        "description": "Clean dark theme inspired by Tokyo Night.",
        "tags": "tokyo-night,dark",
    },
    # Gruvbox Material (MIT)
    {
        "slug": "gruvbox-material",
        "name": "Gruvbox Material",
        "author": "v-pelaez",
        "license": "MIT",
        "homepage": "https://github.com/v-pelaez/discord-theme-gruvbox-material",
        "url": "https://raw.githubusercontent.com/v-pelaez/discord-theme-gruvbox-material/main/GruvboxMaterial.theme.css",
        "description": "Warm retro Gruvbox Material palette for Discord.",
        "tags": "gruvbox,warm,dark",
    },
    # Dracula (MIT)
    {
        "slug": "dracula-official",
        "name": "Dracula Official",
        "author": "Dracula Theme",
        "license": "MIT",
        "homepage": "https://github.com/dracula/betterdiscord",
        "url": "https://raw.githubusercontent.com/dracula/betterdiscord/master/Dracula_Official.theme.css",
        "description": "Official Dracula dark theme.",
        "tags": "dracula,dark",
    },
    {
        "slug": "dracula-vesktop",
        "name": "Dracula (Vesktop)",
        "author": "Dracula Theme",
        "license": "MIT",
        "homepage": "https://github.com/dracula/vesktop-discord",
        "url": "https://raw.githubusercontent.com/dracula/vesktop-discord/main/Dracula.theme.css",
        "description": "Official Dracula theme for Vesktop/Vencord.",
        "tags": "dracula,dark",
    },
    # Solarized (Unlicense)
    {
        "slug": "solarized",
        "name": "Solarized",
        "author": "zeratax",
        "license": "Unlicense",
        "homepage": "https://github.com/zeratax/discord-solarized-theme",
        "url": "https://raw.githubusercontent.com/zeratax/discord-solarized-theme/master/solarizeds.theme.css",
        "description": "Solarized color scheme theme for Discord.",
        "tags": "solarized,retro",
    },
    # DiscordStyles active MIT themes
    {
        "slug": "frosted-glass",
        "name": "Frosted Glass",
        "author": "Gibbu / DiscordStyles",
        "license": "MIT",
        "homepage": "https://github.com/DiscordStyles/FrostedGlass",
        "url": "https://raw.githubusercontent.com/DiscordStyles/FrostedGlass/c87ce3498268bdb3757f20858365c1f4f505cec3/dist/FrostedGlass.theme.css",
        "description": "Display your picture of choice with adjustable blur and brightness.",
        "tags": "discordstyles,glass,blur",
    },
    {
        "slug": "dark-matter",
        "name": "Dark Matter",
        "author": "Tropical / DiscordStyles",
        "license": "MIT",
        "homepage": "https://github.com/DiscordStyles/DarkMatter",
        "url": "https://raw.githubusercontent.com/DiscordStyles/DarkMatter/main/DarkMatter.theme.css",
        "description": "A cold, dark & frosty theme.",
        "tags": "discordstyles,dark,minimal",
    },
    {
        "slug": "softx",
        "name": "SoftX",
        "author": "Gibbu / DiscordStyles",
        "license": "MIT",
        "homepage": "https://github.com/DiscordStyles/SoftX",
        "url": "https://raw.githubusercontent.com/DiscordStyles/SoftX/e10600ca55392f77741c099aa729b12ccba570b5/SoftX.theme.css",
        "description": "A soft and comfy theme for Discord.",
        "tags": "discordstyles,soft,dark",
    },
    {
        "slug": "fluent",
        "name": "Fluent",
        "author": "DiscordStyles",
        "license": "MIT",
        "homepage": "https://github.com/DiscordStyles/Fluent",
        "url": "https://raw.githubusercontent.com/DiscordStyles/Fluent/ea0306b27d8a72bccfdecbf43c8d2076d0e62180/Fluent.theme.css",
        "description": "Brings the look of Windows 11 Fluent Design to Discord.",
        "tags": "discordstyles,fluent,windows",
    },
    {
        "slug": "minimalcord",
        "name": "MinimalCord",
        "author": "Gibbu / DiscordStyles",
        "license": "MIT",
        "homepage": "https://github.com/DiscordStyles/MinimalCord",
        "url": "https://raw.githubusercontent.com/DiscordStyles/MinimalCord/c522850757dc861e4e8e17d151a47bb9ea448dab/dist/MinimalCord.theme.css",
        "description": "Changes Discord enough to give it a fresh feel while staying faithful.",
        "tags": "discordstyles,minimal,dark",
    },
    {
        "slug": "radial-status",
        "name": "RadialStatus",
        "author": "Gibbu / DiscordStyles",
        "license": "MIT",
        "homepage": "https://github.com/DiscordStyles/RadialStatus",
        "url": "https://raw.githubusercontent.com/DiscordStyles/RadialStatus/e361ae760dd8b88f6c187efa11a83e9aea3afd83/RadialStatus.theme.css",
        "description": "Changes the status icons to wrap around the avatar.",
        "tags": "discordstyles,addon,status",
    },
    {
        "slug": "horizontal-server-list",
        "name": "Horizontal Server List",
        "author": "Gibbu / DiscordStyles",
        "license": "MIT",
        "homepage": "https://github.com/DiscordStyles/HorizontalServerList",
        "url": "https://raw.githubusercontent.com/DiscordStyles/HorizontalServerList/3c84189e14869e2bc1a4253b51d0c9d272a51431/HorizontalServerList.theme.css",
        "description": "Moves the server list from the left to the top of Discord.",
        "tags": "discordstyles,addon,layout",
    },
    {
        "slug": "simply-dark",
        "name": "SimplyDark",
        "author": "Gibbu / DiscordStyles",
        "license": "MIT",
        "homepage": "https://github.com/DiscordStyles/SimplyDark",
        "url": "https://discordstyles.github.io/SimplyDark/SimplyDark.theme.css",
        "description": "A simple dark theme by DiscordStyles.",
        "tags": "discordstyles,dark,minimal",
    },
]

# ---------------------------------------------------------------------------
# Helpers: slug, normalization, JSDoc metadata, CSS analysis
# ---------------------------------------------------------------------------

def slugify(text: str, max_len: int = 72) -> str:
    s = text.lower().strip()
    s = re.sub(r"[^a-z0-9]+", "-", s)
    s = s.strip("-")
    if not s:
        s = "item"
    return s[:max_len].strip("-") or "item"


def normalize_key(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", "", text.lower())


def humanize_identifier(name: str) -> str:
    # Remove file extension for _core entries
    base = re.sub(r"\.(tsx?|jsx?|mjs|cjs)$", "", name)
    base = re.sub(r"\.vesktop$", "", base)
    return base


def extract_jsdoc_meta(css_text: str) -> dict[str, str]:
    meta: dict[str, str] = {}
    m = re.match(r"^\s*/\*\*(.*?)\*/", css_text, re.DOTALL)
    if not m:
        return meta
    block = m.group(1)
    for line in block.splitlines():
        lm = re.match(r"^\s*\*?\s*@([a-zA-Z0-9_-]+)\s+(.+?)\s*$", line)
        if lm:
            k = lm.group(1).lower()
            v = lm.group(2).strip()
            if k not in meta and v:
                meta[k] = v[:240]
    return meta


def strip_css_comments(css: str) -> str:
    out: list[str] = []
    i = 0
    n = len(css)
    in_str: str | None = None
    while i < n:
        ch = css[i]
        if in_str is not None:
            out.append(ch)
            if ch == "\\" and i + 1 < n:
                out.append(css[i + 1])
                i += 2
                continue
            if ch == in_str:
                in_str = None
            i += 1
            continue
        if ch in ('"', "'"):
            in_str = ch
            out.append(ch)
            i += 1
            continue
        if ch == "/" and i + 1 < n and css[i + 1] == "*":
            end = css.find("*/", i + 2)
            if end == -1:
                break
            out.append(" ")
            i = end + 2
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def strip_css_comments_and_strings(css: str) -> str:
    """Strip CSS comments and quoted string literals (for strict token audits)."""
    out: list[str] = []
    i = 0
    n = len(css)
    in_str: str | None = None
    while i < n:
        ch = css[i]
        if in_str is not None:
            if ch == "\\" and i + 1 < n:
                i += 2
                continue
            if ch == in_str:
                in_str = None
                out.append('""')
            i += 1
            continue
        if ch in ('"', "'"):
            in_str = ch
            i += 1
            continue
        if ch == "/" and i + 1 < n and css[i + 1] == "*":
            end = css.find("*/", i + 2)
            if end == -1:
                break
            out.append(" ")
            i = end + 2
            continue
        out.append(ch)
        i += 1
    return "".join(out)


_VAR_DECL_RE = re.compile(r"(?:^|[;{\s])(--[a-zA-Z0-9_-]+)\s*:")
_DARK_SEL_RE = re.compile(
    r"\.theme-dark(?![\w-])|prefers-color-scheme\s*:\s*dark|data-theme\s*=\s*[\"']?dark",
    re.IGNORECASE,
)
_LIGHT_SEL_RE = re.compile(
    r"\.theme-light(?![\w-])|prefers-color-scheme\s*:\s*light|data-theme\s*=\s*[\"']?light",
    re.IGNORECASE,
)


def analyze_css(css_text: str) -> tuple[bool, bool, int]:
    stripped = strip_css_comments(css_text)
    vars_found = set(_VAR_DECL_RE.findall(stripped))
    has_dark = bool(_DARK_SEL_RE.search(stripped))
    has_light = bool(_LIGHT_SEL_RE.search(stripped))
    return has_dark, has_light, len(vars_found)


def sanitize_comment_text(text: str) -> str:
    return text.replace("*/", "* /").replace("\r", " ").replace("\n", " ")[:220]


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def ensure_mapping(name: str, entry_id: str) -> tuple[str, str | None, str | None]:
    """Return (support, native_module_key, wasm_package_id) honestly."""
    candidates = [normalize_key(name), normalize_key(entry_id)]
    # Strip source prefixes like "vc-", "eq-", etc.
    cleaned_id = re.sub(r"^(vencord|equicord|betterdiscord|replugged|shelter)-", "", entry_id)
    candidates.append(normalize_key(cleaned_id))

    for c in candidates:
        if c in NATIVE_PLUGIN_ALIASES:
            return "native_module", NATIVE_PLUGIN_ALIASES[c], None
    for c in candidates:
        if c in WASM_PLUGIN_ALIASES:
            return "wasm_package", None, WASM_PLUGIN_ALIASES[c]
    return "web_dom_only", None, None


# ---------------------------------------------------------------------------
# Polite cached HTTP client
# ---------------------------------------------------------------------------

class HttpClient:
    def __init__(
        self,
        cache_dir: Path,
        timeout: int = 20,
        per_host_limit: int = 4,
        retries: int = 3,
    ) -> None:
        self.cache_dir = cache_dir
        self.cache_dir.mkdir(parents=True, exist_ok=True)
        self.timeout = timeout
        self.retries = retries
        self.ssl_ctx = ssl.create_default_context()
        self._host_locks: dict[str, threading.Semaphore] = defaultdict(
            lambda: threading.Semaphore(per_host_limit)
        )
        self._lock_guard = threading.Lock()
        self._github_token = os.environ.get("GITHUB_TOKEN", "").strip()
        self._mem_cache: dict[str, bytes | None] = {}
        self._mem_lock = threading.Lock()
        self.stats_lock = threading.Lock()
        self.requests_made = 0
        self.cache_hits = 0
        self.failures: list[str] = []

    def _host_sem(self, url: str) -> threading.Semaphore:
        host = (urlparse(url).hostname or "default").lower()
        with self._lock_guard:
            return self._host_locks[host]

    def _cache_path(self, url: str) -> Path:
        digest = hashlib.sha256(url.encode("utf-8")).hexdigest()
        return self.cache_dir / digest[:2] / f"{digest}.bin"

    def _record_failure(self, msg: str) -> None:
        with self.stats_lock:
            self.failures.append(msg)

    def get_bytes(
        self,
        url: str,
        *,
        max_bytes: int = MAX_REMOTE_BYTES,
        use_cache: bool = True,
        accept: str | None = None,
        record_404: bool = False,
    ) -> bytes | None:
        parsed = urlparse(url)
        if parsed.scheme != "https":
            return None
        # Safely percent-encode spaces/non-ASCII in upstream URLs (e.g. "Material Blue Discord.theme.css")
        safe_path = quote(parsed.path, safe="/:@!$&'()*+,;=-._~%")
        safe_query = quote(parsed.query, safe="=&/:@!$'()*+,;-._~%")
        url = urlunparse((parsed.scheme, parsed.netloc, safe_path, parsed.params, safe_query, ""))

        with self._mem_lock:
            if use_cache and url in self._mem_cache:
                with self.stats_lock:
                    self.cache_hits += 1
                return self._mem_cache[url]

        cpath = self._cache_path(url)
        if use_cache and cpath.is_file():
            try:
                data = cpath.read_bytes()
                if len(data) <= max_bytes:
                    with self.stats_lock:
                        self.cache_hits += 1
                    with self._mem_lock:
                        self._mem_cache[url] = data
                    return data
            except OSError:
                pass

        headers = {"User-Agent": USER_AGENT}
        if accept:
            headers["Accept"] = accept
        if self._github_token and (parsed.hostname or "").lower() == "api.github.com":
            headers["Authorization"] = f"Bearer {self._github_token}"

        sem = self._host_sem(url)
        last_err = ""
        with sem:
            for attempt in range(self.retries):
                try:
                    req = Request(url, headers=headers, method="GET")
                    with self.stats_lock:
                        self.requests_made += 1
                    with urlopen(req, timeout=self.timeout, context=self.ssl_ctx) as resp:
                        chunks: list[bytes] = []
                        total = 0
                        while True:
                            chunk = resp.read(65536)
                            if not chunk:
                                break
                            total += len(chunk)
                            if total > max_bytes:
                                self._record_failure(f"exceeds max_bytes ({max_bytes}) {url}")
                                return None
                            chunks.append(chunk)
                        data = b"".join(chunks)
                    if use_cache:
                        try:
                            cpath.parent.mkdir(parents=True, exist_ok=True)
                            tmp = cpath.with_suffix(".tmp")
                            tmp.write_bytes(data)
                            tmp.replace(cpath)
                        except OSError:
                            pass
                    with self._mem_lock:
                        self._mem_cache[url] = data
                    return data
                except HTTPError as exc:
                    last_err = f"HTTP {exc.code}"
                    if exc.code == 404:
                        if record_404:
                            self._record_failure(f"404 {url}")
                        if use_cache:
                            with self._mem_lock:
                                self._mem_cache[url] = None
                        return None
                    if exc.code in (403, 429, 500, 502, 503, 504):
                        # Respect Retry-After header when present (bounded)
                        ra = exc.headers.get("Retry-After") if exc.headers else None
                        wait = 1.2 * (2 ** attempt)
                        if ra and ra.isdigit():
                            wait = min(max(float(ra), 1.0), 15.0)
                        if exc.code == 403 and (parsed.hostname or "").lower() == "api.github.com":
                            rem = exc.headers.get("X-RateLimit-Remaining") if exc.headers else None
                            if rem == "0":
                                self._record_failure(f"GitHub rate limit hit: {url}")
                                return None
                        if attempt + 1 < self.retries:
                            time.sleep(wait)
                            continue
                    break
                except (URLError, TimeoutError, OSError, ssl.SSLError, InvalidURL, ValueError) as exc:
                    last_err = str(exc)
                    if attempt + 1 < self.retries:
                        time.sleep(0.8 * (2 ** attempt))
                        continue
                    break

        self._record_failure(f"{last_err} {url}")
        return None

    def get_json(self, url: str, *, use_cache: bool = True) -> Any | None:
        raw = self.get_bytes(url, use_cache=use_cache, accept="application/json")
        if raw is None:
            return None
        try:
            return json.loads(raw.decode("utf-8", errors="replace"))
        except json.JSONDecodeError as exc:
            self._record_failure(f"JSON decode error ({exc}) {url}")
            return None

    def get_text(
        self,
        url: str,
        *,
        max_bytes: int = MAX_SINGLE_CSS_BYTES,
        use_cache: bool = True,
    ) -> str | None:
        raw = self.get_bytes(url, max_bytes=max_bytes, use_cache=use_cache)
        if raw is None:
            return None
        return raw.decode("utf-8", errors="replace")


# ---------------------------------------------------------------------------
# Offline CSS @import inliner & remote url(...) sanitizer
# ---------------------------------------------------------------------------

_IMPORT_HEAD_RE = re.compile(r"@import\s+", re.IGNORECASE)
_URL_CALL_RE = re.compile(r"\burl\s*\(", re.IGNORECASE)


def _parse_import_statement(css: str, start: int) -> tuple[str | None, int]:
    """Parse an `@import ...;` starting at `start` (right after `@import\\s+`).

    Returns `(target_url, end_index_after_semicolon)`.
    """
    n = len(css)
    i = start
    while i < n and css[i].isspace():
        i += 1
    if i >= n:
        return None, n

    target: str | None = None
    if css[i : i + 4].lower() == "url(":
        i += 4
        while i < n and css[i].isspace():
            i += 1
        if i < n and css[i] in ('"', "'"):
            q = css[i]
            i += 1
            buf = []
            while i < n and css[i] != q:
                if css[i] == "\\" and i + 1 < n:
                    buf.append(css[i + 1])
                    i += 2
                    continue
                buf.append(css[i])
                i += 1
            target = "".join(buf).strip()
            if i < n and css[i] == q:
                i += 1
        else:
            buf = []
            while i < n and css[i] != ")":
                buf.append(css[i])
                i += 1
            target = "".join(buf).strip()
        while i < n and css[i] != ")":
            i += 1
        if i < n and css[i] == ")":
            i += 1
    elif css[i] in ('"', "'"):
        q = css[i]
        i += 1
        buf = []
        while i < n and css[i] != q:
            if css[i] == "\\" and i + 1 < n:
                buf.append(css[i + 1])
                i += 2
                continue
            buf.append(css[i])
            i += 1
        target = "".join(buf).strip()
        if i < n and css[i] == q:
            i += 1
    else:
        return None, i

    # Consume trailing media query / layer(...) up to semicolon (or newline if malformed)
    semi = css.find(";", i)
    if semi == -1:
        nl = css.find("\n", i)
        return target, (n if nl == -1 else nl)
    return target, semi + 1


def _parse_url_call(css: str, open_paren_idx: int) -> tuple[str, int]:
    """Given index of `(`, return `(raw_url_value, index_after_closing_paren)`."""
    n = len(css)
    i = open_paren_idx + 1
    while i < n and css[i].isspace():
        i += 1
    if i >= n:
        return "", n
    if css[i] in ('"', "'"):
        q = css[i]
        i += 1
        buf = []
        while i < n and css[i] != q:
            if css[i] == "\\" and i + 1 < n:
                buf.append(css[i + 1])
                i += 2
                continue
            buf.append(css[i])
            i += 1
        val = "".join(buf).strip()
        if i < n and css[i] == q:
            i += 1
        while i < n and css[i] != ")":
            i += 1
        if i < n:
            i += 1
        return val, i
    else:
        buf = []
        while i < n and css[i] != ")":
            buf.append(css[i])
            i += 1
        val = "".join(buf).strip()
        if i < n:
            i += 1
        return val, i


def process_css_offline(
    css_text: str,
    base_url: str | None,
    http: HttpClient,
    *,
    _depth: int = 0,
    _visited: set[str] | None = None,
    _budget: list[int] | None = None,
) -> tuple[str, int, int]:
    """Inline trusted HTTPS `@import` rules and neutralize remote `url(http...)`.

    Returns `(processed_css, imports_inlined, urls_neutralized)`.
    """
    if _visited is None:
        _visited = set()
        if base_url:
            _visited.add(base_url)
    if _budget is None:
        # [remaining_bytes, remaining_imports]
        _budget = [max(0, MAX_TOTAL_CSS_BYTES - len(css_text.encode("utf-8"))), MAX_IMPORTS_PER_THEME]

    out: list[str] = []
    imports_inlined = 0
    urls_neutralized = 0
    i = 0
    n = len(css_text)

    while i < n:
        ch = css_text[i]
        # Preserve comments verbatim (incl. JSDoc @name/@source/@website)
        if ch == "/" and i + 1 < n and css_text[i + 1] == "*":
            end = css_text.find("*/", i + 2)
            if end == -1:
                out.append(css_text[i:])
                break
            out.append(css_text[i : end + 2])
            i = end + 2
            continue

        # Preserve quoted strings verbatim
        if ch in ('"', "'"):
            q = ch
            j = i + 1
            while j < n:
                if css_text[j] == "\\" and j + 1 < n:
                    j += 2
                    continue
                if css_text[j] == q:
                    j += 1
                    break
                j += 1
            out.append(css_text[i:j])
            i = j
            continue

        # Detect @import rule
        if ch == "@" and css_text[i : i + 7].lower() == "@import":
            m = _IMPORT_HEAD_RE.match(css_text, i)
            if m:
                target, end_idx = _parse_import_statement(css_text, m.end())
                if target:
                    resolved = urljoin(base_url, target) if base_url else target
                    parsed = urlparse(resolved)
                    host = (parsed.hostname or "").lower()
                    safe_lbl = sanitize_comment_text(resolved)

                    if host in FONT_SKIP_HOSTS:
                        out.append(f"/* [mashcord-sync] skipped external font import: {safe_lbl} */")
                    elif parsed.scheme == "https" and host in TRUSTED_IMPORT_HOSTS:
                        if _depth >= MAX_IMPORT_DEPTH:
                            out.append(f"/* [mashcord-sync] skipped import (max depth {MAX_IMPORT_DEPTH}): {safe_lbl} */")
                        elif resolved in _visited:
                            out.append(f"/* [mashcord-sync] skipped duplicate/circular import: {safe_lbl} */")
                        elif _budget[1] <= 0:
                            out.append(f"/* [mashcord-sync] skipped import (import count cap): {safe_lbl} */")
                        elif _budget[0] <= 0:
                            out.append(f"/* [mashcord-sync] skipped import (size cap): {safe_lbl} */")
                        else:
                            _visited.add(resolved)
                            _budget[1] -= 1
                            fetched = http.get_text(resolved, max_bytes=MAX_SINGLE_CSS_BYTES)
                            if fetched is None:
                                out.append(f"/* [mashcord-sync] failed to fetch import: {safe_lbl} */")
                            else:
                                fbytes = len(fetched.encode("utf-8"))
                                if fbytes > _budget[0]:
                                    out.append(f"/* [mashcord-sync] skipped import (size cap {fbytes}B): {safe_lbl} */")
                                else:
                                    inlined, sub_imp, sub_url = process_css_offline(
                                        fetched,
                                        resolved,
                                        http,
                                        _depth=_depth + 1,
                                        _visited=_visited,
                                        _budget=_budget,
                                    )
                                    wrapped = (
                                        f"/* [mashcord-sync] begin inlined import: {safe_lbl} */\n"
                                        f"{inlined}\n"
                                        f"/* [mashcord-sync] end inlined import: {safe_lbl} */"
                                    )
                                    wbytes = len(wrapped.encode("utf-8"))
                                    if wbytes > _budget[0]:
                                        out.append(f"/* [mashcord-sync] skipped import (post-process size cap {wbytes}B): {safe_lbl} */")
                                    else:
                                        _budget[0] -= wbytes
                                        out.append(wrapped)
                                        imports_inlined += 1 + sub_imp
                                        urls_neutralized += sub_url
                    elif parsed.scheme in ("http", "https"):
                        out.append(f"/* [mashcord-sync] skipped untrusted remote import: {safe_lbl} */")
                    else:
                        out.append(f"/* [mashcord-sync] skipped local/unsupported import: {safe_lbl} */")
                    i = end_idx
                    continue

        # Detect url(...) calls outside comments/strings
        if ch in ("u", "U") and css_text[i : i + 3].lower() == "url":
            prev_ok = i == 0 or not (css_text[i - 1].isalnum() or css_text[i - 1] in ("-", "_"))
            if prev_ok:
                um = _URL_CALL_RE.match(css_text, i)
                if um:
                    raw_val, end_idx = _parse_url_call(css_text, um.end() - 1)
                    val_low = raw_val.lower()
                    if val_low.startswith("http://") or val_low.startswith("https://") or val_low.startswith("//"):
                        out.append("none /* [offline-url] */")
                        urls_neutralized += 1
                        i = end_idx
                        continue
                    out.append(css_text[i:end_idx])
                    i = end_idx
                    continue

        out.append(ch)
        i += 1

    result = "".join(out)
    if _depth == 0 and urls_neutralized > 0:
        footer = f"\n/* [mashcord-sync] neutralized {urls_neutralized} remote url() reference(s) for offline loading */\n"
        if len(result.encode("utf-8")) + len(footer.encode("utf-8")) <= MAX_TOTAL_CSS_BYTES:
            result += footer
    return result, imports_inlined, urls_neutralized


# ---------------------------------------------------------------------------
# Pure-Python safe Chromium ASAR archive extractor (for Replugged themes)
# ---------------------------------------------------------------------------

def extract_css_from_asar(data: bytes, preferred_main: str | None = None) -> tuple[str | None, str | None]:
    """Safely extract `(css_text, filename)` from an Electron/Chromium ASAR buffer."""
    if len(data) < 16:
        return None, None
    try:
        header_pickle_size, header_obj_size, str_pickle_size, json_len = struct.unpack_from("<IIII", data, 0)
    except struct.error:
        return None, None

    if header_pickle_size < 4 or header_obj_size < 8 or json_len == 0:
        return None, None
    if 16 + json_len > len(data) or json_len > 2 * 1024 * 1024:
        return None, None

    payload_base = 8 + header_obj_size
    if payload_base > len(data):
        return None, None

    try:
        tree = json.loads(data[16 : 16 + json_len].decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None, None

    files_found: list[tuple[str, int, int]] = []

    def walk(node: Any, prefix: str) -> None:
        if not isinstance(node, dict):
            return
        files = node.get("files")
        if not isinstance(files, dict):
            return
        for name, meta in files.items():
            if not isinstance(name, str) or not isinstance(meta, dict):
                continue
            rel = f"{prefix}/{name}" if prefix else name
            if "files" in meta:
                walk(meta, rel)
            elif "size" in meta and "offset" in meta and not meta.get("unpacked"):
                try:
                    size = int(meta["size"])
                    offset = int(meta["offset"])
                except (ValueError, TypeError):
                    continue
                if size < 0 or offset < 0 or size > MAX_SINGLE_CSS_BYTES:
                    continue
                if payload_base + offset + size > len(data):
                    continue
                if rel.lower().endswith(".css"):
                    files_found.append((rel, offset, size))

    walk(tree, "")
    if not files_found:
        return None, None

    chosen: tuple[str, int, int] | None = None
    if preferred_main:
        pref_norm = preferred_main.replace("\\", "/").lstrip("./").lower()
        for item in files_found:
            if item[0].lower() == pref_norm or item[0].lower().endswith("/" + pref_norm):
                chosen = item
                break
    if chosen is None:
        # Prefer .theme.css, then main.css, then largest css
        for item in files_found:
            if item[0].lower().endswith(".theme.css"):
                chosen = item
                break
    if chosen is None:
        chosen = max(files_found, key=lambda x: x[2])

    rel, offset, size = chosen
    raw = data[payload_base + offset : payload_base + offset + size]
    return raw.decode("utf-8", errors="replace"), rel


# ---------------------------------------------------------------------------
# Upstream fetchers
# ---------------------------------------------------------------------------

def fetch_community_themes(http: HttpClient) -> list[dict[str, Any]]:
    print("[themes] Fetching flagship community collections...")
    results: list[dict[str, Any]] = []

    def worker(spec: dict[str, str]) -> dict[str, Any] | None:
        raw = http.get_text(spec["url"], max_bytes=MAX_SINGLE_CSS_BYTES)
        if not raw:
            return None
        meta = extract_jsdoc_meta(raw)
        tags = [t.strip() for t in spec.get("tags", "").split(",") if t.strip()]
        return {
            "id": spec["slug"],
            "name": spec["name"],
            "source": "community",
            "author": spec["author"] or meta.get("author", "Community"),
            "license": spec["license"] or meta.get("license", "Unknown (see upstream)"),
            "homepage": spec["homepage"] or meta.get("source") or meta.get("website", ""),
            "description": spec["description"] or meta.get("description", ""),
            "tags": tags,
            "raw_css": raw,
            "base_url": spec["url"],
            "priority": 100,
        }

    with ThreadPoolExecutor(max_workers=10) as ex:
        futs = [ex.submit(worker, spec) for spec in COMMUNITY_THEME_SPECS]
        for fut in as_completed(futs):
            res = fut.result()
            if res:
                results.append(res)
    print(f"  -> community collections: {len(results)} / {len(COMMUNITY_THEME_SPECS)}")
    return results


def fetch_equicord_themes(http: HttpClient) -> list[dict[str, Any]]:
    print("[themes] Fetching Equicord Themes API...")
    data = http.get_json("https://themes.equicord.org/api/themes")
    if not isinstance(data, list):
        print("  -> Equicord themes unavailable")
        return []

    results: list[dict[str, Any]] = []
    for item in data:
        if not isinstance(item, dict):
            continue
        name = str(item.get("name") or "").strip()
        content_b64 = item.get("content")
        if not name or not isinstance(content_b64, str) or not content_b64:
            continue
        try:
            raw_bytes = base64.b64decode(content_b64, validate=False)
            if len(raw_bytes) > MAX_SINGLE_CSS_BYTES:
                continue
            raw_css = raw_bytes.decode("utf-8", errors="replace")
        except Exception:
            continue

        meta = extract_jsdoc_meta(raw_css)
        author_obj = item.get("author") or {}
        if isinstance(author_obj, dict):
            author = str(author_obj.get("discord_name") or author_obj.get("github_name") or meta.get("author") or "Unknown")
        else:
            author = str(author_obj) or meta.get("author", "Unknown")

        item_id = item.get("id")
        slug = f"eq-{slugify(name)}-{item_id}" if item_id is not None else f"eq-{slugify(name)}"
        src_url = str(item.get("source") or meta.get("source") or meta.get("website") or "https://themes.equicord.org/")
        base_url = src_url if src_url.startswith("https://raw.githubusercontent.com/") else None
        tags = [str(t).strip() for t in (item.get("tags") or []) if str(t).strip()]
        lic = meta.get("license") or "Unknown (see upstream)"
        results.append(
            {
                "id": slug,
                "name": name,
                "source": "equicord",
                "author": author,
                "license": lic,
                "homepage": src_url,
                "description": str(item.get("description") or meta.get("description") or "").strip(),
                "tags": tags,
                "raw_css": raw_css,
                "base_url": base_url,
                "priority": 70,
            }
        )
    print(f"  -> equicord themes: {len(results)}")
    return results


def fetch_betterdiscord_themes_and_plugins(http: HttpClient) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    print("[bd] Fetching BetterDiscord Store v3 (themes + plugins)...")
    themes_json = http.get_json("https://api.betterdiscord.app/v3/store/themes")
    plugins_json = http.get_json("https://api.betterdiscord.app/v3/store/plugins")

    themes: list[dict[str, Any]] = []
    if isinstance(themes_json, list):
        def dl_theme(item: dict[str, Any]) -> dict[str, Any] | None:
            name = str(item.get("name") or "").strip()
            bd_id = item.get("id")
            if not name or bd_id is None:
                return None
            src = str(item.get("latest_source_url") or "").strip()
            raw_css = None
            base_url = None
            if src.startswith("https://"):
                raw_css = http.get_text(src, max_bytes=MAX_SINGLE_CSS_BYTES)
                if raw_css:
                    base_url = src
            if not raw_css:
                fallback = f"https://betterdiscord.app/download?id={bd_id}"
                raw_css = http.get_text(fallback, max_bytes=MAX_SINGLE_CSS_BYTES)
                if raw_css:
                    base_url = fallback
            if not raw_css:
                return None
            meta = extract_jsdoc_meta(raw_css)
            author_obj = item.get("author") or {}
            author = (
                str(author_obj.get("display_name") or author_obj.get("github_name") or author_obj.get("discord_name") or "")
                if isinstance(author_obj, dict)
                else str(author_obj)
            ) or meta.get("author", "Unknown")
            homepage = str(meta.get("source") or meta.get("website") or f"https://betterdiscord.app/theme/{bd_id}")
            tags = [str(t).strip() for t in (item.get("tags") or []) if str(t).strip()]
            lic = meta.get("license") or "Unknown (see upstream)"
            return {
                "id": f"bd-{slugify(name)}-{bd_id}",
                "name": name,
                "source": "betterdiscord",
                "author": author,
                "license": lic,
                "homepage": homepage,
                "description": str(item.get("description") or meta.get("description") or "").strip(),
                "tags": tags,
                "raw_css": raw_css,
                "base_url": base_url,
                "priority": 80,
            }

        with ThreadPoolExecutor(max_workers=10) as ex:
            futs = [ex.submit(dl_theme, item) for item in themes_json if isinstance(item, dict)]
            for fut in as_completed(futs):
                res = fut.result()
                if res:
                    themes.append(res)
    print(f"  -> betterdiscord themes: {len(themes)}")

    plugins: list[dict[str, Any]] = []
    if isinstance(plugins_json, list):
        for item in plugins_json:
            if not isinstance(item, dict):
                continue
            name = str(item.get("name") or "").strip()
            bd_id = item.get("id")
            if not name:
                continue
            author_obj = item.get("author") or {}
            author = (
                str(author_obj.get("display_name") or author_obj.get("github_name") or author_obj.get("discord_name") or "Unknown")
                if isinstance(author_obj, dict)
                else str(author_obj or "Unknown")
            )
            tags = [str(t).strip() for t in (item.get("tags") or []) if str(t).strip()]
            homepage = f"https://betterdiscord.app/plugin/{bd_id}" if bd_id is not None else str(item.get("latest_source_url") or "")
            plugins.append(
                {
                    "id": f"bd-plugin-{slugify(name)}-{bd_id}" if bd_id is not None else f"bd-plugin-{slugify(name)}",
                    "name": name,
                    "source": "betterdiscord",
                    "author": author,
                    "license": str(item.get("license") or "Unknown (see upstream)"),
                    "homepage": homepage,
                    "description": str(item.get("description") or "").strip(),
                    "tags": tags,
                }
            )
    print(f"  -> betterdiscord store plugins: {len(plugins)}")
    return themes, plugins


def _fetch_replugged_paginated(http: HttpClient, kind: str) -> list[dict[str, Any]]:
    items: list[dict[str, Any]] = []
    page = 1
    while page <= 20:
        url = f"https://replugged.dev/api/v1/store/list/{kind}?items=100&page={page}"
        payload = http.get_json(url)
        if not isinstance(payload, dict):
            break
        results = payload.get("results")
        if not isinstance(results, list) or not results:
            break
        items.extend(x for x in results if isinstance(x, dict))
        num_pages = payload.get("numPages")
        if isinstance(num_pages, int) and page >= num_pages:
            break
        if len(results) < 100:
            break
        page += 1
    return items


def _replugged_author(item: dict[str, Any]) -> str:
    author = item.get("author")
    if isinstance(author, list):
        names = [str(a.get("name") or "") for a in author if isinstance(a, dict) and a.get("name")]
        return ", ".join(names) or "Unknown"
    if isinstance(author, dict):
        return str(author.get("name") or author.get("github") or "Unknown")
    return str(author or "Unknown")


def _replugged_homepage(item: dict[str, Any]) -> str:
    src = item.get("source")
    if isinstance(src, dict):
        stype = str(src.get("type") or "").lower()
        sid = str(src.get("id") or "").strip()
        if stype == "github" and sid:
            return f"https://github.com/{sid}"
    ident = str(item.get("id") or "")
    return f"https://replugged.dev/store/{ident}" if ident else "https://replugged.dev/store"


def fetch_replugged_themes_and_plugins(http: HttpClient) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    print("[rp] Fetching Replugged Store v1 (themes + plugins)...")
    raw_themes = _fetch_replugged_paginated(http, "theme")
    raw_plugins = _fetch_replugged_paginated(http, "plugin")

    themes: list[dict[str, Any]] = []

    def dl_rp_theme(item: dict[str, Any]) -> dict[str, Any] | None:
        ident = str(item.get("id") or "").strip()
        name = str(item.get("name") or ident).strip()
        if not ident or not name:
            return None
        preferred_main = str(item.get("main") or "") or None
        raw_css: str | None = None
        base_url: str | None = None

        asar_url = f"https://replugged.dev/api/v1/store/{ident}.asar"
        asar_bytes = http.get_bytes(asar_url, max_bytes=MAX_REMOTE_BYTES)
        if asar_bytes:
            raw_css, _entry_name = extract_css_from_asar(asar_bytes, preferred_main=preferred_main)

        if not raw_css:
            # Fallback to GitHub raw source if declared
            src = item.get("source")
            if isinstance(src, dict) and str(src.get("type") or "").lower() == "github":
                repo = str(src.get("id") or "").strip()
                if repo and preferred_main:
                    clean_main = preferred_main.lstrip("./")
                    for branch in ("main", "master"):
                        raw_url = f"https://raw.githubusercontent.com/{repo}/{branch}/{clean_main}"
                        cand = http.get_text(raw_url, max_bytes=MAX_SINGLE_CSS_BYTES)
                        if cand:
                            raw_css = cand
                            base_url = raw_url
                            break

        if not raw_css:
            return None

        meta = extract_jsdoc_meta(raw_css)
        lic = str(item.get("license") or meta.get("license") or "Unknown (see upstream)").strip()
        return {
            "id": f"rp-{slugify(ident)}",
            "name": name,
            "source": "replugged",
            "author": _replugged_author(item),
            "license": lic,
            "homepage": _replugged_homepage(item),
            "description": str(item.get("description") or meta.get("description") or "").strip(),
            "tags": ["replugged"],
            "raw_css": raw_css,
            "base_url": base_url,
            "priority": 90 if "MIT" in lic or "Apache" in lic else 60,
        }

    with ThreadPoolExecutor(max_workers=8) as ex:
        futs = [ex.submit(dl_rp_theme, item) for item in raw_themes]
        for fut in as_completed(futs):
            res = fut.result()
            if res:
                themes.append(res)
    print(f"  -> replugged themes: {len(themes)} / {len(raw_themes)}")

    plugins: list[dict[str, Any]] = []
    for item in raw_plugins:
        ident = str(item.get("id") or "").strip()
        name = str(item.get("name") or ident).strip()
        if not ident or not name:
            continue
        plugins.append(
            {
                "id": f"rp-plugin-{slugify(ident)}",
                "name": name,
                "source": "replugged",
                "author": _replugged_author(item),
                "license": str(item.get("license") or "Unknown (see upstream)").strip(),
                "homepage": _replugged_homepage(item),
                "description": str(item.get("description") or "").strip(),
                "tags": ["replugged"],
            }
        )
    print(f"  -> replugged plugins: {len(plugins)}")
    return themes, plugins


def _extract_ts_define_plugin_meta(ts_text: str) -> tuple[str | None, str | None]:
    # Lightweight regex for definePlugin({ name: "...", description: "..." })
    name_m = re.search(r"""\bname\s*:\s*(["'`])([^"'`\r\n]{1,120})\1""", ts_text)
    desc_m = re.search(r"""\bdescription\s*:\s*(["'`])([^"'`\r\n]{1,260})\1""", ts_text)
    return (name_m.group(2).strip() if name_m else None, desc_m.group(2).strip() if desc_m else None)


def _fetch_github_tree(http: HttpClient, repo: str, branch: str) -> list[dict[str, Any]]:
    data = http.get_json(f"https://api.github.com/repos/{repo}/git/trees/{branch}?recursive=1")
    if isinstance(data, dict) and isinstance(data.get("tree"), list):
        return [n for n in data["tree"] if isinstance(n, dict)]
    return []


def fetch_vencord_plugins(http: HttpClient) -> list[dict[str, Any]]:
    print("[plugins] Indexing Vencord (Vendicated/Vencord)...")
    tree = _fetch_github_tree(http, "Vendicated/Vencord", "main")
    entry_paths: dict[str, str] = {}
    core_files: dict[str, str] = {}
    for node in tree:
        if node.get("type") != "blob":
            continue
        p = str(node.get("path") or "")
        m = re.match(r"^src/plugins/([^/_][^/]*)/index\.(tsx?|jsx?)$", p)
        if m:
            entry_paths.setdefault(m.group(1), p)
            continue
        mc = re.match(r"^src/plugins/_core/([^/]+\.(?:tsx?|jsx?))$", p)
        if mc:
            core_files[mc.group(1)] = p

    def worker(dir_name: str, path: str, is_core: bool) -> dict[str, Any]:
        raw = http.get_text(
            f"https://raw.githubusercontent.com/Vendicated/Vencord/main/{path}",
            max_bytes=MAX_PLUGIN_RAW_BYTES,
        )
        p_name, p_desc = _extract_ts_define_plugin_meta(raw) if raw else (None, None)
        display_name = p_name or humanize_identifier(dir_name)
        slug = f"vc-{slugify(humanize_identifier(dir_name))}"
        return {
            "id": slug,
            "name": display_name,
            "source": "vencord",
            "author": "Vencord contributors",
            "license": "GPL-3.0-or-later",
            "homepage": f"https://github.com/Vendicated/Vencord/tree/main/{path}",
            "description": p_desc or ("Vencord core module." if is_core else "Vencord plugin (TypeScript/Webpack patch)."),
            "tags": ["vencord", "core"] if is_core else ["vencord"],
        }

    tasks = [(k, v, False) for k, v in sorted(entry_paths.items())]
    tasks.extend((k, v, True) for k, v in sorted(core_files.items()))
    plugins: list[dict[str, Any]] = []
    with ThreadPoolExecutor(max_workers=12) as ex:
        futs = [ex.submit(worker, k, v, c) for k, v, c in tasks]
        for fut in as_completed(futs):
            plugins.append(fut.result())
    print(f"  -> vencord plugins: {len(plugins)}")
    return plugins


def fetch_equicord_plugins(http: HttpClient) -> list[dict[str, Any]]:
    print("[plugins] Indexing Equicord exclusive (Equicord/Equicord src/equicordplugins)...")
    tree = _fetch_github_tree(http, "Equicord/Equicord", "main")
    entry_paths: dict[str, str] = {}
    core_files: dict[str, str] = {}
    for node in tree:
        if node.get("type") != "blob":
            continue
        p = str(node.get("path") or "")
        m = re.match(r"^src/equicordplugins/([^/_][^/]*)/index\.(tsx?|jsx?)$", p)
        if m:
            entry_paths.setdefault(m.group(1), p)
            continue
        mc = re.match(r"^src/equicordplugins/_core/([^/]+\.(?:tsx?|jsx?))$", p)
        if mc:
            core_files[mc.group(1)] = p

    def worker(dir_name: str, path: str, is_core: bool) -> dict[str, Any]:
        raw = http.get_text(
            f"https://raw.githubusercontent.com/Equicord/Equicord/main/{path}",
            max_bytes=MAX_PLUGIN_RAW_BYTES,
        )
        p_name, p_desc = _extract_ts_define_plugin_meta(raw) if raw else (None, None)
        display_name = p_name or humanize_identifier(dir_name)
        slug = f"eq-{slugify(humanize_identifier(dir_name))}"
        return {
            "id": slug,
            "name": display_name,
            "source": "equicord",
            "author": "Equicord contributors",
            "license": "GPL-3.0-or-later",
            "homepage": f"https://github.com/Equicord/Equicord/tree/main/{path}",
            "description": p_desc or ("Equicord core module." if is_core else "Equicord exclusive plugin (TypeScript/Webpack patch)."),
            "tags": ["equicord", "core"] if is_core else ["equicord"],
        }

    tasks = [(k, v, False) for k, v in sorted(entry_paths.items())]
    tasks.extend((k, v, True) for k, v in sorted(core_files.items()))
    plugins: list[dict[str, Any]] = []
    with ThreadPoolExecutor(max_workers=12) as ex:
        futs = [ex.submit(worker, k, v, c) for k, v, c in tasks]
        for fut in as_completed(futs):
            plugins.append(fut.result())
    print(f"  -> equicord exclusive plugins: {len(plugins)}")
    return plugins


def fetch_mwittrien_addons(http: HttpClient) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    print("[bd] Indexing mwittrien/BetterDiscordAddons...")
    # Use Contents API (tiny payload) instead of recursive git tree (>11 MiB of _res assets)
    p_list = http.get_json("https://api.github.com/repos/mwittrien/BetterDiscordAddons/contents/Plugins?ref=master")
    t_list = http.get_json("https://api.github.com/repos/mwittrien/BetterDiscordAddons/contents/Themes?ref=master")

    plugin_names: list[str] = []
    if isinstance(p_list, list):
        for item in p_list:
            if isinstance(item, dict) and item.get("type") == "dir":
                name = str(item.get("name") or "")
                if name and not name.startswith(("_", ".")):
                    plugin_names.append(name)

    theme_names: list[str] = []
    if isinstance(t_list, list):
        for item in t_list:
            if isinstance(item, dict) and item.get("type") == "dir":
                name = str(item.get("name") or "")
                if name and not name.startswith(("_", ".")):
                    theme_names.append(name)

    plugins: list[dict[str, Any]] = []
    for pname in sorted(plugin_names):
        plugins.append(
            {
                "id": f"bd-mwittrien-{slugify(pname)}",
                "name": pname,
                "source": "betterdiscord",
                "author": "DevilBro (mwittrien)",
                "license": "GPL-2.0",
                "homepage": f"https://github.com/mwittrien/BetterDiscordAddons/tree/master/Plugins/{pname}",
                "description": f"BetterDiscord plugin by DevilBro ({pname}).",
                "tags": ["betterdiscord", "mwittrien"],
            }
        )

    themes: list[dict[str, Any]] = []

    def dl_theme(tname: str) -> dict[str, Any] | None:
        raw_url = f"https://raw.githubusercontent.com/mwittrien/BetterDiscordAddons/master/Themes/{tname}/{tname}.theme.css"
        raw_css = http.get_text(raw_url, max_bytes=MAX_SINGLE_CSS_BYTES)
        if not raw_css:
            return None
        meta = extract_jsdoc_meta(raw_css)
        return {
            "id": f"bd-mwittrien-{slugify(tname)}",
            "name": meta.get("name") or tname,
            "source": "betterdiscord",
            "author": meta.get("author") or "DevilBro (mwittrien)",
            "license": "GPL-2.0",
            "homepage": f"https://github.com/mwittrien/BetterDiscordAddons/tree/master/Themes/{tname}",
            "description": meta.get("description") or f"BetterDiscord theme by DevilBro ({tname}).",
            "tags": ["betterdiscord", "mwittrien"],
            "raw_css": raw_css,
            "base_url": raw_url,
            "priority": 85,
        }

    with ThreadPoolExecutor(max_workers=6) as ex:
        futs = [ex.submit(dl_theme, k) for k in sorted(theme_names)]
        for fut in as_completed(futs):
            res = fut.result()
            if res:
                themes.append(res)

    print(f"  -> mwittrien plugins: {len(plugins)}, themes: {len(themes)}")
    return themes, plugins


def fetch_shelter_plugins(http: HttpClient) -> list[dict[str, Any]]:
    print("[plugins] Indexing Shelter (SpikeHD/shelter-plugins)...")
    tree = _fetch_github_tree(http, "SpikeHD/shelter-plugins", "main")
    branch = "main"
    if not tree:
        tree = _fetch_github_tree(http, "SpikeHD/shelter-plugins", "master")
        branch = "master"

    manifests: dict[str, str] = {}
    plugin_dirs: set[str] = set()
    for node in tree:
        p = str(node.get("path") or "")
        m = re.match(r"^plugins/([^/_][^/]*)(?:/(.+))?$", p)
        if not m:
            continue
        pname, rest = m.group(1), m.group(2)
        plugin_dirs.add(pname)
        if rest == "plugin.json" and node.get("type") == "blob":
            manifests[pname] = p

    def worker(pname: str) -> dict[str, Any]:
        meta: dict[str, Any] = {}
        if pname in manifests:
            raw = http.get_json(f"https://raw.githubusercontent.com/SpikeHD/shelter-plugins/{branch}/{manifests[pname]}")
            if isinstance(raw, dict):
                meta = raw
        return {
            "id": f"sh-{slugify(pname)}",
            "name": str(meta.get("name") or pname).strip(),
            "source": "shelter",
            "author": str(meta.get("author") or "SpikeHD").strip(),
            "license": "GPL-3.0",
            "homepage": f"https://github.com/SpikeHD/shelter-plugins/tree/{branch}/plugins/{pname}",
            "description": str(meta.get("description") or "Shelter plugin (web/DOM patch).").strip(),
            "tags": ["shelter"],
        }

    plugins: list[dict[str, Any]] = []
    with ThreadPoolExecutor(max_workers=8) as ex:
        futs = [ex.submit(worker, p) for p in sorted(plugin_dirs)]
        for fut in as_completed(futs):
            plugins.append(fut.result())
    print(f"  -> shelter plugins: {len(plugins)}")
    return plugins


# ---------------------------------------------------------------------------
# Verification (--verify)
# ---------------------------------------------------------------------------

def verify_output(out_dir: Path) -> int:
    index_path = out_dir / "index.json"
    themes_dir = out_dir / "themes"
    md_path = out_dir / "THIRD_PARTY_COMMUNITY.md"

    errors: list[str] = []
    if not index_path.is_file():
        print(f"FAIL: missing {index_path}")
        return 1
    if not md_path.is_file():
        errors.append(f"missing {md_path}")
    if not themes_dir.is_dir():
        errors.append(f"missing {themes_dir}")

    data = json.loads(index_path.read_text(encoding="utf-8"))
    if data.get("schema_version") != 1:
        errors.append(f"unexpected schema_version: {data.get('schema_version')}")
    entries = data.get("entries")
    if not isinstance(entries, list) or not entries:
        errors.append("entries is empty or not a list")
        print("FAIL:", errors)
        return 1

    seen_ids: set[str] = set()
    referenced_files: set[str] = set()
    theme_count = 0
    plugin_count = 0
    themes_with_vars = 0
    by_source: Counter[str] = Counter()
    by_support: Counter[str] = Counter()
    over_256k = 0
    total_theme_bytes = 0

    required_keys = {
        "id",
        "name",
        "kind",
        "source",
        "support",
        "native_module_key",
        "wasm_package_id",
        "theme_file",
        "sha256",
        "author",
        "license",
        "homepage",
        "description",
        "tags",
        "has_dark",
        "has_light",
        "extracted_vars_count",
    }

    for e in entries:
        missing = required_keys - set(e.keys())
        if missing:
            errors.append(f"entry {e.get('id')} missing keys: {sorted(missing)}")
            continue
        eid = e["id"]
        if eid in seen_ids:
            errors.append(f"duplicate id: {eid}")
        seen_ids.add(eid)
        by_source[e["source"]] += 1
        by_support[e["support"]] += 1

        if e["native_module_key"] is not None and e["native_module_key"] not in VALID_NATIVE_MODULE_KEYS:
            errors.append(f"invalid native_module_key on {eid}: {e['native_module_key']}")
        if e["wasm_package_id"] is not None and e["wasm_package_id"] not in VALID_EXISTING_WASM_PACKAGES:
            errors.append(f"invalid wasm_package_id on {eid}: {e['wasm_package_id']}")

        if e["kind"] == "theme":
            theme_count += 1
            if e["support"] != "theme_ready":
                errors.append(f"theme {eid} has support={e['support']}")
            if e["extracted_vars_count"] > 0:
                themes_with_vars += 1
            tf = e["theme_file"]
            if not tf or not tf.startswith("themes/") or not tf.endswith(".theme.css"):
                errors.append(f"invalid theme_file on {eid}: {tf}")
                continue
            referenced_files.add(tf)
            fpath = out_dir / tf
            if not fpath.is_file():
                errors.append(f"missing theme file: {fpath}")
                continue
            raw_bytes = fpath.read_bytes()
            total_theme_bytes += len(raw_bytes)
            if len(raw_bytes) > 256 * 1024:
                over_256k += 1
            if len(raw_bytes) > MAX_TOTAL_CSS_BYTES:
                errors.append(f"theme {eid} exceeds {MAX_TOTAL_CSS_BYTES} bytes ({len(raw_bytes)})")
            actual_sha = sha256_bytes(raw_bytes)
            if actual_sha != e["sha256"]:
                errors.append(f"sha256 mismatch on {eid}: expected {e['sha256']} got {actual_sha}")

            # Verify no live @import or remote url(http...) outside comments/strings
            stripped = strip_css_comments_and_strings(raw_bytes.decode("utf-8", errors="replace"))
            if re.search(r"@import\s+(?:url\s*\(|[\"'])", stripped, re.IGNORECASE):
                errors.append(f"un-neutralized @import in {tf}")
            if re.search(r"\burl\s*\(\s*[\"']?\s*(?:https?:)?//", stripped, re.IGNORECASE):
                errors.append(f"un-neutralized remote url() in {tf}")
        elif e["kind"] == "plugin":
            plugin_count += 1
            if e["support"] == "native_module" and not e["native_module_key"]:
                errors.append(f"native_module plugin {eid} missing native_module_key")
            if e["support"] == "wasm_package" and not e["wasm_package_id"]:
                errors.append(f"wasm_package plugin {eid} missing wasm_package_id")
            if e["support"] == "web_dom_only" and (e["native_module_key"] or e["wasm_package_id"]):
                errors.append(f"web_dom_only plugin {eid} unexpectedly has module/wasm mapping")
        else:
            errors.append(f"invalid kind on {eid}: {e['kind']}")

    if themes_dir.is_dir():
        on_disk = {f"themes/{p.name}" for p in themes_dir.iterdir() if p.is_file()}
        orphans = sorted(on_disk - referenced_files)
        if orphans:
            errors.append(f"orphan theme files ({len(orphans)}): {orphans[:5]}")

    stats = data.get("stats") or {}
    if stats.get("themes") != theme_count or stats.get("plugins") != plugin_count:
        errors.append(f"stats mismatch: stats={stats.get('themes')}/{stats.get('plugins')} actual={theme_count}/{plugin_count}")

    total_bytes = total_theme_bytes + index_path.stat().st_size + (md_path.stat().st_size if md_path.is_file() else 0)
    print(
        f"VERIFY SUMMARY: themes={theme_count} (with_vars={themes_with_vars}, >256KiB={over_256k}), "
        f"plugins={plugin_count}, total_size={total_bytes / (1024*1024):.2f} MiB"
    )
    print(f"  by_source:  {dict(sorted(by_source.items()))}")
    print(f"  by_support: {dict(sorted(by_support.items()))}")

    if errors:
        print(f"FAIL: {len(errors)} error(s):")
        for err in errors[:30]:
            print(f"  - {err}")
        return 1

    print("PASS: all checks passed")
    return 0


# ---------------------------------------------------------------------------
# THIRD_PARTY_COMMUNITY.md generator
# ---------------------------------------------------------------------------

def render_third_party_md(
    entries: list[dict[str, Any]],
    generated_at: str,
    stats: dict[str, Any],
) -> str:
    themes = [e for e in entries if e["kind"] == "theme"]
    plugins = [e for e in entries if e["kind"] == "plugin"]

    lic_themes = Counter(e["license"] for e in themes)
    lic_plugins = Counter(e["license"] for e in plugins)

    lines = [
        "# MashCord Community Ecosystem — Third-Party Credits & Licenses",
        "",
        f"> Generated automatically by `extensions/sync_ecosystem.py` on `{generated_at}`.",
        f"> Total indexed entries: **{len(entries)}** (**{len(themes)}** offline CSS themes, **{len(plugins)}** indexed plugins).",
        "",
        "## Important Redistribution & Compatibility Notes",
        "",
        "- **Themes (`themes/*.theme.css`)**: CSS stylesheets are fetched from public upstream repositories/APIs, trusted HTTPS `@import` rules are inlined offline (depth ≤ 4, ≤ 512 KiB/file, ≤ 1.5 MiB/theme), and external `url(http...)` values are neutralized so MashCord loads themes strictly offline.",
        "- **Plugins (`index.json` metadata only)**: No upstream JavaScript/TypeScript plugin code is bundled or executed. MashCord only maps compatible plugins honestly to its native Rust `PowerModuleId` modules (`native_module`) or existing sandboxed Wasm packages (`wasm_package`). DOM/Webpack-coupled Discord plugins are clearly marked `web_dom_only`.",
        "- **Licenses**: Entries marked `Unknown (see upstream)` originate from stores whose JSON API omits an SPDX license field (e.g. BetterDiscord Store v3, Equicord Themes API). Verify upstream repository terms before redistributing individual stylesheets.",
        "",
        "## Upstream Sources & Counts",
        "",
        "| Source | Upstream Endpoint / Repository | Themes | Plugins | Notes / Typical License |",
        "| :--- | :--- | ---: | ---: | :--- |",
        f"| **Community Collections** | `catppuccin/discord`, `refact0r/midnight-discord`, `refact0r/system24`, `ClearVision/ClearVision-v7`, `rose-pine/discord`, `Dyzean/Tokyo-Night`, `v-pelaez/discord-theme-gruvbox-material`, `dracula/*`, `zeratax/discord-solarized-theme`, `DiscordStyles/*` | {sum(1 for e in themes if e['source']=='community')} | 0 | Mostly `MIT`, `Apache-2.0`, `Unlicense` |",
        f"| **Equicord** | `https://themes.equicord.org/api/themes` + `Equicord/Equicord` (`src/equicordplugins`) | {sum(1 for e in themes if e['source']=='equicord')} | {sum(1 for e in plugins if e['source']=='equicord')} | Plugins: `GPL-3.0-or-later`; Themes: per-header `@license` |",
        f"| **BetterDiscord** | `https://api.betterdiscord.app/v3/store/*` + `mwittrien/BetterDiscordAddons` | {sum(1 for e in themes if e['source']=='betterdiscord')} | {sum(1 for e in plugins if e['source']=='betterdiscord')} | Store v3 lacks SPDX field; `mwittrien` is `GPL-2.0` |",
        f"| **Replugged** | `https://replugged.dev/api/v1/store/*` (themes extracted from `.asar`) | {sum(1 for e in themes if e['source']=='replugged')} | {sum(1 for e in plugins if e['source']=='replugged')} | Explicit SPDX license per item (mostly `MIT`) |",
        f"| **Vencord** | `Vendicated/Vencord` (`src/plugins` + `_core`) | 0 | {sum(1 for e in plugins if e['source']=='vencord')} | `GPL-3.0-or-later` |",
        f"| **Shelter** | `SpikeHD/shelter-plugins` | 0 | {sum(1 for e in plugins if e['source']=='shelter')} | `GPL-3.0` |",
        "",
        "## Support Breakdown",
        "",
        "| Support Tier | Count |",
        "| :--- | ---: |",
    ]
    for k, v in sorted(stats["by_support"].items()):
        lines.append(f"| `{k}` | {v} |")

    lines.extend(
        [
            "",
            "## License Distribution (Themes)",
            "",
            "| License | Count |",
            "| :--- | ---: |",
        ]
    )
    for k, v in lic_themes.most_common():
        lines.append(f"| `{k}` | {v} |")

    lines.extend(
        [
            "",
            "## License Distribution (Plugins)",
            "",
            "| License | Count |",
            "| :--- | ---: |",
        ]
    )
    for k, v in lic_plugins.most_common():
        lines.append(f"| `{k}` | {v} |")

    lines.extend(
        [
            "",
            "## Complete Theme Credits",
            "",
            "| Theme | Source | Author | License | Vars | Dark/Light |",
            "| :--- | :--- | :--- | :--- | ---: | :---: |",
        ]
    )
    for t in sorted(themes, key=lambda x: (x["source"], x["name"].lower())):
        nm = t["name"].replace("|", "\\|")
        au = t["author"].replace("|", "\\|")
        lc = t["license"].replace("|", "\\|")
        dl = f"{'D' if t['has_dark'] else '-'}/{'L' if t['has_light'] else '-'}"
        hp = t["homepage"]
        label = f"[{nm}]({hp})" if hp.startswith("https://") else nm
        lines.append(f"| {label} | `{t['source']}` | {au} | `{lc}` | {t['extracted_vars_count']} | `{dl}` |")

    lines.append("")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Main sync pipeline
# ---------------------------------------------------------------------------

def sync(args: argparse.Namespace) -> int:
    out_dir = Path(args.out).resolve()
    themes_dir = out_dir / "themes"
    cache_dir = Path(args.cache_dir).resolve()

    if args.skip_fetch:
        if args.verify:
            return verify_output(out_dir)
        print("Nothing to do (--skip-fetch without --verify).")
        return 0

    http = HttpClient(cache_dir=cache_dir, timeout=args.timeout)
    t0 = time.monotonic()

    # 1. Fetch upstream data
    raw_themes: list[dict[str, Any]] = []
    raw_plugins: list[dict[str, Any]] = []

    raw_themes.extend(fetch_community_themes(http))
    raw_themes.extend(fetch_equicord_themes(http))
    bd_themes, bd_store_plugins = fetch_betterdiscord_themes_and_plugins(http)
    raw_themes.extend(bd_themes)
    raw_plugins.extend(bd_store_plugins)
    rp_themes, rp_plugins = fetch_replugged_themes_and_plugins(http)
    raw_themes.extend(rp_themes)
    raw_plugins.extend(rp_plugins)
    mw_themes, mw_plugins = fetch_mwittrien_addons(http)
    raw_themes.extend(mw_themes)
    raw_plugins.extend(fetch_vencord_plugins(http))
    raw_plugins.extend(fetch_equicord_plugins(http))
    raw_plugins.extend(fetch_shelter_plugins(http))

    # Dedup mwittrien plugins against BD store plugins by normalized name (enrich license if matched)
    bd_by_norm: dict[str, dict[str, Any]] = {}
    for p in bd_store_plugins:
        bd_by_norm[normalize_key(p["name"])] = p
    added_mw = 0
    for mp in mw_plugins:
        nk = normalize_key(mp["name"])
        if nk in bd_by_norm:
            if bd_by_norm[nk]["license"].startswith("Unknown"):
                bd_by_norm[nk]["license"] = "GPL-2.0"
        else:
            raw_plugins.append(mp)
            added_mw += 1
    print(f"[bd] mwittrien dedup: {len(mw_plugins) - added_mw} merged into store v3, {added_mw} unique added")

    # 2. Inline @import & neutralize remote url(...) for themes in parallel
    print(f"[css] Processing {len(raw_themes)} themes offline (@import inline + url neutralize)...")

    def process_theme(t: dict[str, Any]) -> dict[str, Any]:
        processed, n_imp, n_url = process_css_offline(t["raw_css"], t.get("base_url"), http)
        has_dark, has_light, vars_count = analyze_css(processed)
        css_bytes = processed.encode("utf-8")
        digest = sha256_bytes(css_bytes)
        return {
            **t,
            "processed_css": processed,
            "css_bytes": css_bytes,
            "sha256": digest,
            "has_dark": has_dark,
            "has_light": has_light,
            "extracted_vars_count": vars_count,
            "imports_inlined": n_imp,
            "urls_neutralized": n_url,
        }

    processed_themes: list[dict[str, Any]] = []
    with ThreadPoolExecutor(max_workers=args.max_workers) as ex:
        futs = [ex.submit(process_theme, t) for t in raw_themes]
        for fut in as_completed(futs):
            processed_themes.append(fut.result())

    # Sort by priority desc so flagship MIT/Apache community collections win dedup on identical SHA256
    processed_themes.sort(key=lambda x: (-x["priority"], x["source"], x["id"]))

    seen_sha: set[str] = set()
    used_ids: set[str] = set()
    final_themes: list[dict[str, Any]] = []
    dedup_skipped = 0
    total_imports = 0
    total_urls_neutralized = 0

    themes_dir.mkdir(parents=True, exist_ok=True)
    written_files: set[str] = set()

    for t in processed_themes:
        if t["sha256"] in seen_sha:
            dedup_skipped += 1
            continue
        seen_sha.add(t["sha256"])

        base_id = t["id"]
        uid = base_id
        suffix = 2
        while uid in used_ids:
            uid = f"{base_id}-{suffix}"
            suffix += 1
        used_ids.add(uid)

        fname = f"{uid}.theme.css"
        fpath = themes_dir / fname
        fpath.write_bytes(t["css_bytes"])
        written_files.add(fname)

        total_imports += t["imports_inlined"]
        total_urls_neutralized += t["urls_neutralized"]

        final_themes.append(
            {
                "id": uid,
                "name": t["name"],
                "kind": "theme",
                "source": t["source"],
                "support": "theme_ready",
                "native_module_key": None,
                "wasm_package_id": None,
                "theme_file": f"themes/{fname}",
                "sha256": t["sha256"],
                "author": t["author"],
                "license": t["license"],
                "homepage": t["homepage"],
                "description": t["description"],
                "tags": t["tags"],
                "has_dark": t["has_dark"],
                "has_light": t["has_light"],
                "extracted_vars_count": t["extracted_vars_count"],
            }
        )

    # Remove stale theme files from previous runs (idempotency)
    for existing in themes_dir.iterdir():
        if existing.is_file() and existing.name not in written_files:
            existing.unlink()

    print(
        f"  -> wrote {len(final_themes)} unique themes "
        f"(dedup_skipped={dedup_skipped}, imports_inlined={total_imports}, urls_neutralized={total_urls_neutralized})"
    )

    # 3. Build plugin entries with honest mapping
    final_plugins: list[dict[str, Any]] = []
    for p in sorted(raw_plugins, key=lambda x: (x["source"], x["name"].lower(), x["id"])):
        base_id = p["id"]
        uid = base_id
        suffix = 2
        while uid in used_ids:
            uid = f"{base_id}-{suffix}"
            suffix += 1
        used_ids.add(uid)
        support, native_key, wasm_id = ensure_mapping(p["name"], uid)
        final_plugins.append(
            {
                "id": uid,
                "name": p["name"],
                "kind": "plugin",
                "source": p["source"],
                "support": support,
                "native_module_key": native_key,
                "wasm_package_id": wasm_id,
                "theme_file": None,
                "sha256": None,
                "author": p["author"],
                "license": p["license"],
                "homepage": p["homepage"],
                "description": p["description"],
                "tags": p["tags"],
                "has_dark": False,
                "has_light": False,
                "extracted_vars_count": 0,
            }
        )

    entries = sorted(final_themes, key=lambda x: (x["source"], x["id"])) + final_plugins
    by_source = dict(sorted(Counter(e["source"] for e in entries).items()))
    by_support = dict(sorted(Counter(e["support"] for e in entries).items()))
    generated_at = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    stats = {
        "themes": len(final_themes),
        "plugins": len(final_plugins),
        "by_source": by_source,
        "by_support": by_support,
    }

    index_payload = {
        "schema_version": 1,
        "generated_at": generated_at,
        "stats": stats,
        "entries": entries,
    }

    out_dir.mkdir(parents=True, exist_ok=True)
    index_path = out_dir / "index.json"
    index_path.write_text(json.dumps(index_payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    md_path = out_dir / "THIRD_PARTY_COMMUNITY.md"
    md_path.write_text(render_third_party_md(entries, generated_at, stats), encoding="utf-8")

    elapsed = time.monotonic() - t0
    print(
        f"[done] Generated {len(final_themes)} themes + {len(final_plugins)} plugins "
        f"in {elapsed:.1f}s (http_reqs={http.requests_made}, cache_hits={http.cache_hits}, failures={len(http.failures)})"
    )
    if http.failures:
        print(f"  sample failures ({len(http.failures)} total):")
        for f in http.failures[:10]:
            print(f"    - {f}")

    if args.verify:
        return verify_output(out_dir)
    return 0


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    default_out = Path(__file__).resolve().parent / "community"
    default_cache = Path(tempfile.gettempdir()) / "mashcord_ecosystem_cache"
    p = argparse.ArgumentParser(description="Sync MashCord community theme/plugin ecosystem.")
    p.add_argument("--out", default=str(default_out), help="Output directory (default: extensions/community)")
    p.add_argument(
        "--cache-dir",
        default=str(default_cache),
        help="HTTP cache directory outside repo (default: system temp dir)",
    )
    p.add_argument("--verify", action="store_true", help="Verify generated index.json, SHA256 hashes, and CSS hygiene")
    p.add_argument("--skip-fetch", action="store_true", help="Skip fetching (useful with --verify)")
    p.add_argument("--max-workers", type=int, default=12, help="Max concurrent CSS processing workers")
    p.add_argument("--timeout", type=int, default=20, help="Per-request HTTP timeout in seconds")
    return p.parse_args(argv)


if __name__ == "__main__":
    sys.exit(sync(parse_args()))
