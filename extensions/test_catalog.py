"""Run with python test_catalog.py; no external test dependencies."""
import json

import catalog
import pack

assert len(catalog.CAPABILITIES) == 56
assert len(catalog.SURFACES) == 11
theme = (catalog.ROOT / "themes/ocean.mashcord-extension").read_bytes()
plugin = (catalog.ROOT / "plugins/packages/message-delete-protector.mashcord-extension").read_bytes()
assert catalog.validate(theme)["id"] == "mashcord-ocean"
assert catalog.validate(plugin)["kind"] == "plugin"
rpc = (catalog.ROOT / "plugins/packages/custom-rpc.mashcord-extension").read_bytes()
assert catalog.validate(rpc)["capabilities"] == ["rich_presence", "storage"]
proxy = (catalog.ROOT / "plugins/packages/api-proxy.mashcord-extension").read_bytes()
assert catalog.validate(proxy)["capabilities"] == ["api_proxy", "storage"]

# New capabilities (>4 caps), cross-capability rules, and all 11 action surfaces.
expanded = json.loads(plugin)
expanded["manifest"]["capabilities"] = [
    "interface_tweaks",
    "context_menus",
    "appearance",
    "message_events",
    "app_events",
    "data_events",
    "action_feedback",
    "data_queries",
]
expanded["manifest"]["actions"] = [
    {"id": "activate", "label": "Activate", "surface": "activation"},
    {"id": "panel", "label": "Panel", "surface": "panel"},
    {"id": "on-msg", "label": "On Message", "surface": "message_event"},
    {"id": "on-app", "label": "On App", "surface": "app_event"},
    {"id": "on-tick", "label": "Tick", "surface": "tick"},
    {"id": "user-menu", "label": "User Menu", "surface": "user"},
    {"id": "chan-menu", "label": "Channel Menu", "surface": "channel"},
    {"id": "srv-menu", "label": "Server Menu", "surface": "server"},
    {"id": "role-menu", "label": "Role Menu", "surface": "role"},
]
assert len(catalog.validate(json.dumps(expanded).encode())["actions"]) == 9

for data, mutate in (
    (proxy, lambda p: p["manifest"].update(capabilities=["api_proxy", "composer"])),
    (proxy, lambda p: p["manifest"]["actions"][0].update(surface="message")),
    (theme, lambda p: p["manifest"].update(id="../escape")),
    (theme, lambda p: p["manifest"].update(capabilities=["composer"])),
    (theme, lambda p: p.update(cover_image=[256])),
    (plugin, lambda p: p["manifest"].update(source="https://user:secret@example.com")),
    (plugin, lambda p: p["manifest"].update(source="https://example.org:8443/source")),
    (plugin, lambda p: p.update(wasm=[0, 1])),
    (plugin, lambda p: p["manifest"].update(capabilities=["unknown"])),
    (plugin, lambda p: p["manifest"]["actions"][0].update(surface="composer")),
    (plugin, lambda p: p["manifest"].update(capabilities=["data_events"])),
    (plugin, lambda p: p["manifest"].update(capabilities=["action_feedback", "app_events"])),
    (plugin, lambda p: p["manifest"].update(capabilities=["data_queries", "app_events"])),
    (plugin, lambda p: p["manifest"].update(actions=[{"id": "u", "label": "U", "surface": "user"}])),
    (plugin, lambda p: p["manifest"].update(actions=[{"id": "t", "label": "T", "surface": "tick"}])),
    (
        plugin,
        lambda p: p["manifest"].update(
            capabilities=["appearance"],
            actions=[
                {"id": "t1", "label": "T1", "surface": "tick"},
                {"id": "t2", "label": "T2", "surface": "tick"},
            ],
        ),
    ),
    (
        plugin,
        lambda p: p["manifest"].update(
            capabilities=["message_events"],
            actions=[
                {"id": "m1", "label": "M1", "surface": "message_event"},
                {"id": "m2", "label": "M2", "surface": "message_event"},
            ],
        ),
    ),
    (
        plugin,
        lambda p: p["manifest"].update(
            capabilities=["app_events"],
            actions=[
                {"id": "a1", "label": "A1", "surface": "app_event"},
                {"id": "a2", "label": "A2", "surface": "app_event"},
            ],
        ),
    ),
):
    invalid = json.loads(data)
    mutate(invalid)
    try:
        catalog.validate(json.dumps(invalid).encode())
    except ValueError:
        pass
    else:
        raise AssertionError("invalid extension accepted")
# Equicord-derived packages distribute both source and full GPL text in an inert
# Wasm custom section. The section does not introduce imports or executable behavior.
expected_gpl = (catalog.ROOT / "licenses/Equicord-GPL-3.0.txt").read_bytes().replace(b"\r\n", b"\n")
for stem in ["offline-composer-tools", "text-commands", "view-raw-message", "external-search-tools"]:
    packaged = json.loads((catalog.ROOT / f"plugins/packages/{stem}.mashcord-extension").read_bytes())
    wasm = bytes(packaged["wasm"])
    licenses = [
        payload.replace(b"\r\n", b"\n")
        for name, payload in pack.custom_sections(wasm)
        if name == pack.LICENSE_SECTION
    ]
    assert licenses == [expected_gpl], stem
    assert pack.embed_license(wasm, expected_gpl) == wasm

# Pins are compared by content; a catalog pinned to another repository is always re-pinned.
pinned = json.loads((catalog.ROOT / "catalog.json").read_bytes())
for entry in pinned["entries"]:
    commit = entry["source_commit"]
    for value in [entry] + ([entry["preview"]] if "preview" in entry else []):
        key = "release_url" if value is entry else "url"
        value[key] = value[key].replace("ViceVerse-cz/MashCord-extensions/" + commit + "/", catalog.REPOSITORY + "/" + commit + "/extensions/")
moved = json.loads(json.dumps(pinned))
for entry in moved["entries"]:
    old = entry["source_commit"]
    entry["source_commit"] = "f" * 40
    for value in [entry] + ([entry["preview"]] if "preview" in entry else []):
        key = "release_url" if value is entry else "url"
        value[key] = value[key].replace(old, "f" * 40)
assert catalog.content(pinned, catalog.REPOSITORY) == catalog.content(moved, catalog.REPOSITORY) is not None
assert catalog.content(pinned, "ViceVerse-cz/Other") is None
moved["entries"][0]["sha256"] = "0" * 64
assert catalog.content(pinned, catalog.REPOSITORY) != catalog.content(moved, catalog.REPOSITORY)
print("Theme/plugin identity, byte, capability, action and URL checks passed.")
