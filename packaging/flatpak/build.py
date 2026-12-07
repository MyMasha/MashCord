"""Prepare locked offline sources and build an unsigned Flatpak bundle on Linux."""

import argparse
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tomllib
from urllib.parse import urlsplit


ROOT = Path(__file__).resolve().parents[2]
DEFAULT_REPO_URL = "https://viceverse-cz.github.io/MashCord/flatpak/repo"


def clean_git_env():
    return {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}


def output(*args, cwd=ROOT):
    return subprocess.check_output(args, cwd=cwd, text=True, env=clean_git_env()).strip()


def validate_repo_url(repo_url):
    parsed = urlsplit(repo_url)
    try:
        _ = parsed.port
    except ValueError as exc:
        raise ValueError("--repo-url has an invalid port") from exc
    if (parsed.scheme != "https" or not parsed.hostname
            or parsed.username is not None or parsed.password is not None
            or parsed.query or parsed.fragment
            or any(c in "@?#" or c.isspace() or ord(c) < 0x20 or ord(c) == 0x7f for c in repo_url)):
        raise ValueError("--repo-url must be an HTTPS URL without credentials, query, fragment, or whitespace")
    return repo_url


def _reject_symlink_path(path):
    for candidate in (path, *path.parents):
        if candidate.is_symlink():
            raise ValueError(f"Refusing symlink destination: {candidate}")


def generate_flatpakref(repo_url=DEFAULT_REPO_URL):
    validate_repo_url(repo_url)
    return f"""[Flatpak Ref]
Name=cz.viceverse.mashcord
Branch=master
Title=MashCord
Comment=Fast, secure and lightweight native Discord client
Icon=https://viceverse-cz.github.io/MashCord/icons/mashcord.png
Url={repo_url}
RuntimeRepo=https://flathub.org/repo/flathub.flatpakrepo
IsRuntime=false
"""


def prepare(destination):
    if platform.system() != "Linux":
        raise ValueError("Flatpak preparation requires a native Linux Rust toolchain")
    _reject_symlink_path(destination)
    pin = tomllib.loads((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
    sysroot = Path(output("rustup", "run", pin, "rustc", "--print", "sysroot"))
    version = output(str(sysroot / "bin/rustc"), "--version").split()[1]
    manifest = json.loads((ROOT / "packaging/flatpak/cz.viceverse.mashcord.json").read_text(encoding="utf-8"))
    pin_pattern = re.compile(rf"=\s*{re.escape(pin)}(?:[^0-9A-Za-z._-]|$)")
    if version != pin or not pin_pattern.search(manifest["modules"][0]["build-commands"][0]):
        raise ValueError("Flatpak manifest and installed Rust must match rust-toolchain.toml")
    destination.mkdir(parents=True, exist_ok=False)
    source = destination / "source"
    source.mkdir()
    # Copy tracked working-tree inputs only: never private untracked files or target/.
    entries = subprocess.check_output(
        ["git", "ls-files", "--stage", "-z"], cwd=ROOT, env=clean_git_env()
    ).decode("utf-8").split("\0")
    root_resolved = ROOT.resolve()
    paths = set()
    for entry in filter(None, entries):
        metadata, name = entry.split("\t", 1)
        mode = metadata.split()[0]
        # A gitlink records a submodule commit, not a file or vendorable source tree.
        if mode == "160000":
            continue
        rel = Path(name)
        if rel.is_absolute() or ".." in rel.parts:
            raise ValueError(f"Refusing unsafe tracked path: {name}")
        if mode == "120000":
            raise ValueError(f"Refusing symlink source: {name}")
        paths.add(name)
    for name in sorted(paths):
        current = ROOT
        for part in Path(name).parts:
            current = current / part
            if current.is_symlink():
                raise ValueError(f"Refusing symlink source: {name}")
        src = current
        if not src.resolve().is_relative_to(root_resolved):
            raise ValueError(f"Refusing symlink source: {name}")
        dest = source / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dest)
    shutil.copytree(sysroot, source / "flatpak-rust", symlinks=False)
    config = output("rustup", "run", pin, "cargo", "vendor", "--locked", "cargo-vendor", cwd=source)
    with (source / ".cargo/config.toml").open("a", encoding="utf-8") as stream:
        stream.write("\n" + config + "\n")
    (destination / "cz.viceverse.mashcord.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path, help="New build directory; existing paths are refused")
    parser.add_argument("--prepare-only", action="store_true")
    parser.add_argument("--repo-url", default=DEFAULT_REPO_URL,
                        help="Hosted OSTree repository URL for the generated .flatpakref")
    args = parser.parse_args()
    validate_repo_url(args.repo_url)
    _reject_symlink_path(args.destination)
    destination = args.destination.resolve()
    prepare(destination)
    if not args.prepare_only:
        env = clean_git_env()
        subprocess.run(["flatpak-builder", "--user", "--repo=repo", "build",
                        "cz.viceverse.mashcord.json"], cwd=destination, env=env, check=True)
        subprocess.run(["flatpak", "build-update-repo", "--generate-static-deltas", "repo"],
                       cwd=destination, env=env, check=True)
        subprocess.run(["flatpak", "build-bundle", "--runtime-repo=https://flathub.org/repo/flathub.flatpakrepo",
                        "repo", "MashCord-linux.flatpak", "cz.viceverse.mashcord"], cwd=destination, env=env, check=True)
        (destination / "mashcord.flatpakref").write_text(
            generate_flatpakref(args.repo_url), encoding="utf-8"
        )


if __name__ == "__main__":
    main()
