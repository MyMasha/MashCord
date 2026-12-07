"""Build and inspect unsigned native Linux packages from xtask's release files.

No installation or application launch. Uses only Python's standard library and
distribution packaging/desktop tools; run through cargo xtask package.
"""

import argparse
import filecmp
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile


def output(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def checked(*args, cwd=None):
    subprocess.run(args, cwd=cwd, check=True)


def _reject_symlink_components(path, base=None, label="package input"):
    path = Path(path)
    if base is not None:
        base = Path(base)
        path.relative_to(base)
    for candidate in (*reversed(tuple(path.parents)), path):
        if candidate.is_symlink():
            raise ValueError(f"Refusing symlink in {label}: {candidate}")


def copy(source, destination, manifest=None, base=None):
    manifest = source if manifest is None else manifest
    _reject_symlink_components(source, base)
    if manifest is not source:
        _reject_symlink_components(manifest)
    _reject_symlink_components(destination, label="package output")
    if source.is_dir():
        destination.mkdir(parents=True, exist_ok=True)
        for child in sorted(manifest.iterdir()):
            copy(source / child.name, destination / child.name, child, base=base)
    else:
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)


def payload_files(root):
    return sorted(p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file())


def stage_payload(root, stage, prefix="usr"):
    """Copy the shared, allowlisted native/Flatpak installation payload."""
    if prefix not in {"usr", "app"}:
        raise ValueError("Installation prefix must be usr or app")
    _reject_symlink_components(root, label="package input")
    _reject_symlink_components(stage, label="package output")
    doc = stage / prefix / "share/doc/mashcord"
    desktop = stage / prefix / "share/applications/cz.viceverse.mashcord.desktop"
    for target in (
        stage / prefix / "bin/mashcord",
        desktop,
        stage / prefix / "share/icons/hicolor",
        doc / "licenses",
    ):
        _reject_symlink_components(target, label="package output")
    copy(root / "mashcord", stage / prefix / "bin/mashcord", base=root)
    copy(Path("packaging/linux/mashcord.desktop"), desktop)
    copy(Path("packaging/linux/hicolor"), stage / prefix / "share/icons/hicolor")
    for name in ["README.md", "LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md"]:
        copy(root / name, doc / name, base=root)
    for name in ["NotoSansCJK-LICENSE.txt", "NotoSansArabic-OFL.txt", "NotoSansMath-OFL.txt", "NotoSansSymbols2-OFL.txt", "Inter-OFL.txt",
                 "Bangers-OFL.txt", "BioRhyme-OFL.txt", "CherryBombOne-OFL.txt", "Chicle-OFL.txt",
                 "Compagnon-OFL.txt", "MuseoModerno-OFL.txt", "PixelifySans-OFL.txt", "Ribes-OFL.txt",
                 "Sinistre-OFL.txt", "ZillaSlab-OFL.txt", "PlaypenSans-OFL.txt", "Orbitron-OFL.txt",
                 "NewRocker-OFL.txt", "Kalam-OFL.txt",
                 "Twemoji-CC-BY-4.0.txt", "Unicode-LICENSE.txt", "Phosphor-Icons-MIT.txt",
                 "Simple-Icons-CC0.txt"]:
        copy(root / "licenses" / name, doc / "licenses" / name, base=root)
    for name in ["files", "notifications", "login", "audio", "voice", "dependencies"]:
        copy(root / "licenses" / name, doc / "licenses" / name, Path("assets/licenses") / name, base=root)
    for path in [stage, *stage.rglob("*")]:
        if path.is_symlink():
            raise ValueError(f"Refusing symlink in package output: {path}")
        path.chmod(0o755 if path.is_dir() or path == stage / prefix / "bin/mashcord" else 0o644)


def smoke(package, stage, temporary, version, architecture, depends):
    fields = {
        "Package": "mashcord", "Version": version, "Architecture": architecture,
        "Depends": depends,
    }
    for field, expected in fields.items():
        actual = output("dpkg-deb", "--field", str(package), field)
        if actual != expected:
            raise ValueError(f"Package {field}: expected {expected!r}, got {actual!r}")
    # Inspect before extraction; never extract links, device nodes or traversal paths.
    archive = temporary / "payload.tar"
    with archive.open("wb") as stream:
        subprocess.run(["dpkg-deb", "--fsys-tarfile", str(package)], stdout=stream, check=True)
    with tarfile.open(archive) as contents:
        for member in contents:
            path = Path(member.name)
            expected_mode = 0o755 if member.isdir() or member.name == "./usr/bin/mashcord" else 0o644
            if (path.is_absolute() or ".." in path.parts
                    or not (member.isfile() or member.isdir())
                    or member.mode != expected_mode or member.uid or member.gid):
                raise ValueError(f"Unsafe package entry or incorrect mode/owner: {member.name}")
    extracted = temporary / "extracted"
    checked("dpkg-deb", "--extract", str(package), str(extracted))
    if any(p.is_symlink() for p in extracted.rglob("*")):
        raise ValueError("Package payload contains unexpected symlink")
    expected = [name for name in payload_files(stage) if not name.startswith("DEBIAN/")]
    if payload_files(extracted) != expected:
        raise ValueError("Package payload differs from staged allowlist")
    for name in expected:
        if not filecmp.cmp(stage / name, extracted / name, shallow=False):
            raise ValueError(f"Package changed file contents: {name}")
    control = temporary / "extracted-control"
    checked("dpkg-deb", "--control", str(package), str(control))
    if payload_files(control) != ["control"]:
        raise ValueError("Unexpected control files or maintainer scripts")
    checked("desktop-file-validate", str(extracted / "usr/share/applications/cz.viceverse.mashcord.desktop"))
    libraries = output("ldd", str(extracted / "usr/bin/mashcord"))
    if "not found" in libraries:
        raise ValueError(f"Unresolved packaged executable dependencies:\n{libraries}")
    print(f"Debian package smoke passed: {len(expected)} files; executable, desktop entry, "
          "metadata, ownership, content and host shared-library closure verified.")


def validate_version(version):
    if not re.fullmatch(
            r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?",
            version):
        raise ValueError("Expected a semantic application version")


def split_semver(version):
    base, plus, build = version.partition("+")
    core, dash, prerelease = base.partition("-")
    return core, prerelease if dash else None, build if plus else None


def validate_cpio(archive):
    """Validate an SVR4 newc/crc cpio stream before extraction."""
    total_size = archive.stat().st_size
    saw_trailer = False
    with archive.open("rb") as stream:
        while True:
            entry_start = stream.tell()
            header = stream.read(110)
            if len(header) != 110:
                raise ValueError("Truncated RPM cpio header")
            magic = header[:6]
            if magic not in {b"070701", b"070702"}:
                raise ValueError(f"Unsupported RPM cpio format: {magic!r}")
            if not re.fullmatch(rb"[0-9A-Fa-f]{104}", header[6:]):
                raise ValueError("Malformed RPM cpio header")
            mode = int(header[14:22], 16)
            nlink = int(header[38:46], 16)
            filesize = int(header[54:62], 16)
            namesize = int(header[94:102], 16)
            if namesize <= 0 or namesize > 4096:
                raise ValueError(f"Unsafe RPM cpio name size: {namesize}")
            if filesize < 0:
                raise ValueError(f"Unsafe RPM cpio file size: {filesize}")
            raw_name = stream.read(namesize)
            if len(raw_name) != namesize or not raw_name.endswith(b"\x00"):
                raise ValueError("Malformed RPM cpio entry name")
            name_bytes = raw_name[:-1]
            if b"\x00" in name_bytes:
                raise ValueError("Embedded NUL byte in RPM cpio entry name")
            try:
                name = name_bytes.decode("utf-8")
            except UnicodeDecodeError as exc:
                raise ValueError("Non-UTF-8 RPM cpio entry name") from exc
            name_pad = (4 - ((110 + namesize) % 4)) % 4
            if len(stream.read(name_pad)) != name_pad:
                raise ValueError("Truncated RPM cpio name padding")
            data_pad = (4 - (filesize % 4)) % 4
            if name == "TRAILER!!!":
                if filesize != 0:
                    raise ValueError("Unexpected data in RPM cpio trailer")
                saw_trailer = True
                break
            if "\n" in name or "\r" in name:
                raise ValueError(f"Unsafe RPM cpio path: {name!r}")
            if not (stat.S_ISREG(mode) or stat.S_ISDIR(mode)):
                raise ValueError(f"Unsafe RPM cpio entry: {name!r}")
            if mode & 0o7000:
                raise ValueError(f"Unsafe RPM cpio special mode bits: {name!r}")
            if stat.S_ISREG(mode) and nlink > 1:
                raise ValueError(f"Unsafe RPM cpio hardlink: {name!r}")
            if stat.S_ISDIR(mode) and filesize != 0:
                raise ValueError(f"Unsafe RPM cpio directory payload: {name!r}")
            entry_path = Path(name)
            if not name or entry_path.is_absolute() or ".." in entry_path.parts:
                raise ValueError(f"Unsafe RPM cpio path: {name!r}")
            next_offset = stream.tell() + filesize + data_pad
            if next_offset <= entry_start or next_offset > total_size:
                raise ValueError("Truncated RPM cpio payload")
            stream.seek(next_offset)
    if not saw_trailer:
        raise ValueError("Missing RPM cpio trailer")


def check_elf(executable, expected_machine):
    if executable.is_symlink() or not executable.is_file():
        raise ValueError("Expected a native little-endian 64-bit ELF executable")
    with executable.open("rb") as stream:
        header = stream.read(20)
    if (sys.platform != "linux" or expected_machine is None or len(header) != 20
            or header[:6] != b"\x7fELF\x02\x01"
            or struct.unpack("<H", header[18:20])[0] != expected_machine):
        raise ValueError("Expected a native little-endian 64-bit ELF executable")


def package(root, application_version):
    if sys.platform != "linux":
        raise ValueError("Debian packaging must run natively on Debian/Ubuntu Linux")
    _reject_symlink_components(root, label="package input")
    validate_version(application_version)
    architecture = output("dpkg", "--print-architecture")
    machine = {"amd64": 62, "arm64": 183}.get(architecture)
    if machine is None:
        raise ValueError(f"Unverified Debian package architecture: {architecture}")
    # Rust and dpkg must agree: do not label a cross-built binary as the host arch.
    check_elf(root / "mashcord", machine)
    core, prerelease, build = split_semver(application_version)
    version = f"{core}{f'~{prerelease}' if prerelease else ''}{f'+{build}' if build else ''}-1"
    checked("dpkg", "--validate-version", "--", version)
    # A fresh owned directory prevents stale files, logs or credentials in dist
    # from entering a package. TemporaryDirectory removes only this invocation.
    with tempfile.TemporaryDirectory(prefix="mashcord-debian-package-") as directory:
        temporary = Path(directory).resolve()
        stage = temporary / "debian/mashcord"
        stage_payload(root, stage)
        debian = temporary / "debian"
        debian.mkdir(exist_ok=True)
        (debian / "control").write_text(
            "Source: mashcord\nSection: net\nPriority: optional\n"
            "Maintainer: MashCord contributors <noreply@github.com>\n\n"
            "Package: mashcord\nArchitecture: any\nDescription: Unofficial native Discord client\n",
            encoding="utf-8")
        (stage / "DEBIAN").mkdir()
        dependencies = output("dpkg-shlibdeps", "-O", "debian/mashcord/usr/bin/mashcord", cwd=temporary)
        depends = next((line.removeprefix("shlibs:Depends=") for line in dependencies.splitlines()
                        if line.startswith("shlibs:Depends=")), None)
        if depends is None:
            raise ValueError("dpkg-shlibdeps did not emit shlibs:Depends")
        # dlopen libraries and desktop services are invisible to ELF DT_NEEDED.
        depends += (", libvulkan1, libegl1, libxkbcommon0, libxkbcommon-x11-0, "
                    "libwayland-client0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, "
                    "dbus-user-session | dbus-x11, xdg-desktop-portal, gstreamer1.0-plugins-good, gstreamer1.0-plugins-base, gstreamer1.0-pipewire")
        installed_kib = sum(1 if p.is_dir() else max(1, (p.stat().st_size + 1023) // 1024)
                            for p in stage.rglob("*"))
        control = stage / "DEBIAN/control"
        control.write_text(
            f"Package: mashcord\nVersion: {version}\nArchitecture: {architecture}\n"
            "Section: net\nPriority: optional\n"
            "Maintainer: MashCord contributors <noreply@github.com>\n"
            "Homepage: https://github.com/ViceVerse-cz/MashCord\n"
            f"Installed-Size: {installed_kib}\nDepends: {depends}\n"
            # apt installs Recommends by default; a keyring or desktop-specific portal would
            # pull a whole desktop. The desktop provides both, and logins fall back to a file.
            "Recommends: gstreamer1.0-plugins-bad, gstreamer1.0-gl, gstreamer1.0-libav\n"
            "Suggests: gnome-keyring | kwalletmanager | keepassxc, "
            "xdg-desktop-portal-gtk | xdg-desktop-portal-kde | xdg-desktop-portal-wlr\n"
            "Description: Unofficial native Discord client\n"
            " Native Rust desktop client for existing Discord accounts.\n"
            " Unofficial, experimental, and not endorsed by Discord.\n",
            encoding="utf-8")
        for path in [stage, *stage.rglob("*")]:
            path.chmod(0o755 if path.is_dir() or path == stage / "usr/bin/mashcord" else 0o644)
        checked("desktop-file-validate", str(stage / "usr/share/applications/cz.viceverse.mashcord.desktop"))
        artifact = root / f"mashcord_{version}_{architecture}.deb"
        candidate = temporary / artifact.name
        checked("dpkg-deb", "--root-owner-group", "-Zxz", "--build", str(stage), str(candidate))
        smoke(candidate, stage, temporary, version, architecture, depends)
        if artifact.is_symlink():
            raise ValueError(f"Refusing to overwrite symlink output: {artifact}")
        shutil.copyfile(candidate, artifact)
        print(f"Unsigned Debian package: {artifact} ({artifact.stat().st_size} bytes; "
              f"Installed-Size {installed_kib} KiB).")
        print(f"Runtime dependencies: {depends}; recommends GStreamer plugins for inline "
              "attachment video and suggests a Secret Service provider.")


def native_elf(root):
    machine = {"x86_64": 62, "aarch64": 183}.get(platform.machine())
    check_elf(root / "mashcord", machine)


def check_payload(stage, extracted):
    if any(p.is_symlink() for p in extracted.rglob("*")):
        raise ValueError("Package payload contains unexpected symlink")
    expected = payload_files(stage)
    if payload_files(extracted) != expected:
        raise ValueError("Package payload differs from staged allowlist")
    for name in expected:
        path = extracted / name
        if path.is_symlink() or not filecmp.cmp(stage / name, path, shallow=False):
            raise ValueError(f"Package changed file contents: {name}")


def native_package(root, application_version, format):
    _reject_symlink_components(root, label="package input")
    native_elf(root)
    # Versions enter native metadata and shell build recipes: accept semver only.
    validate_version(application_version)
    if format == "dir":
        destination = root / "linux-root"
        # Never recursively delete a previous tree supplied by another invocation.
        if destination.exists() or destination.is_symlink():
            raise ValueError(f"Staging destination already exists; move it aside first: {destination}")
        stage_payload(root, destination)
        print(f"Linux installation tree: {destination}")
        return
    os_release = platform.freedesktop_os_release()
    distro = os_release["ID"]
    if (format == "rpm" and distro not in {"fedora", "opensuse-tumbleweed"}
            or format == "arch" and distro != "arch"
            and "arch" not in os_release.get("ID_LIKE", "").split()):
        raise ValueError(f"Build {format} natively on its supported distribution, not {distro}")
    if format == "arch" and os.getuid() == 0:
        raise ValueError("Run Arch builds as an unprivileged user; makepkg refuses root")
    with tempfile.TemporaryDirectory(prefix="mashcord-linux-package-") as directory:
        temporary = Path(directory).resolve()
        stage = temporary / "payload"
        stage_payload(root, stage)
        checked("desktop-file-validate", str(stage / "usr/share/applications/cz.viceverse.mashcord.desktop"))
        libraries = output("ldd", str(stage / "usr/bin/mashcord"))
        if "not found" in libraries:
            raise ValueError(f"Unresolved packaged executable dependencies:\n{libraries}")
        if format == "rpm":
            artifact = rpm_package(temporary, stage, application_version, distro)
        else:
            artifact = arch_package(temporary, stage, application_version, libraries)
        destination = root / artifact.name
        if destination.is_symlink():
            raise ValueError(f"Refusing to overwrite symlink output: {destination}")
        shutil.copyfile(artifact, destination)
        print(f"Unsigned native {distro} package: {destination} ({destination.stat().st_size} bytes)")


def rpm_package(temporary, stage, application_version, distro):
    core, prerelease, build = split_semver(application_version)
    pre_part = f"~{prerelease.replace('-', '.')}" if prerelease else ""
    build_part = f"+{build.replace('-', '.')}" if build else ""
    version = f"{core}{pre_part}{build_part}"
    release = "1.fc" + platform.freedesktop_os_release()["VERSION_ID"] if distro == "fedora" else "1.suse"
    if not re.fullmatch(r"1\.(?:fc[0-9]+|suse)", release):
        raise ValueError("Unsupported RPM distribution version")
    # SONAME capabilities work with both Fedora and openSUSE package naming.
    # rpmbuild adds the executable's actual ELF dependencies automatically.
    requires = [f"{soname}()(64bit)" for soname in [
        "libvulkan.so.1", "libEGL.so.1", "libxkbcommon.so.0", "libxkbcommon-x11.so.0",
        "libwayland-client.so.0", "libX11.so.6", "libX11-xcb.so.1", "libXcursor.so.1",
        "libXi.so.6", "libXrandr.so.2"]] + [
            "dbus" if distro == "fedora" else "dbus-1", "xdg-desktop-portal",
            "gstreamer1-plugins-good" if distro == "fedora" else "gstreamer-plugins-good",
            "gstreamer1-plugins-base" if distro == "fedora" else "gstreamer-plugins-base",
            "pipewire-gstreamer" if distro == "fedora" else "gstreamer-plugin-pipewire"]
    plugins = "gstreamer1-plugins-base" if distro == "fedora" else "gstreamer-plugins-base"
    spec = temporary / "mashcord.spec"
    spec.write_text(
        "%global debug_package %{nil}\n%global __os_install_post %{nil}\n"
        "%global _build_id_links none\n"
        f"Name: mashcord\nVersion: {version}\nRelease: {release}\n"
        "Summary: Unofficial native Discord client\nLicense: MIT OR Apache-2.0\n"
        "URL: https://github.com/ViceVerse-cz/MashCord\n"
        + "\n".join(f"Requires: {item}" for item in requires)
        + f"\nRecommends: {plugins}\nSuggests: gnome-keyring\n"
        "\n%description\nNative Rust client for existing Discord accounts, including voice.\n"
        "Unofficial, experimental, and not endorsed by Discord.\n"
        "\n%install\nmkdir -p %{buildroot}\ncp -a %{_mashcord_payload}/. %{buildroot}/\n"
        "\n%files\n%defattr(-,root,root,-)\n/usr/bin/mashcord\n"
        "/usr/share/applications/cz.viceverse.mashcord.desktop\n/usr/share/doc/mashcord\n"
        + "".join(f"/{name}\n" for name in payload_files(stage) if name.startswith("usr/share/icons/")),
        encoding="utf-8")
    # Paths are passed as RPM macro values; reject macro/shell metacharacters.
    if not re.fullmatch(r"[/A-Za-z0-9_.-]+", str(temporary)):
        raise ValueError("RPM temporary directory must have a simple absolute path")
    checked("rpmbuild", "-bb", "--define", f"_topdir {temporary}/rpm",
            "--define", f"_mashcord_payload {stage}", str(spec))
    artifact, = (temporary / "rpm/RPMS").rglob("*.rpm")
    actual = output("rpm", "-qp", "--qf", "%{NAME}\n%{VERSION}\n%{RELEASE}\n%{ARCH}", str(artifact))
    if actual != f"mashcord\n{version}\n{release}\n{platform.machine()}":
        raise ValueError(f"Incorrect RPM metadata: {actual}")
    if output("rpm", "-qp", "--scripts", str(artifact)):
        raise ValueError("Unexpected RPM install scripts")
    listing = output("rpm", "-qp", "--qf", "[%{FILENAMES}\t%{FILEMODES:octal}\t%{FILEUSERNAME}\t%{FILEGROUPNAME}\n]", str(artifact))
    for line in listing.splitlines():
        name, mode, user, group = line.split("\t")
        if not name.startswith("/") or name.startswith("//") or ".." in Path(name).parts:
            raise ValueError(f"Unexpected RPM payload entry: {line}")
        path = stage / name.removeprefix("/")
        expected_mode = 0o40755 if path.is_dir() else 0o100755 if name == "/usr/bin/mashcord" else 0o100644
        if not path.exists() or int(mode, 8) != expected_mode or user != "root" or group != "root":
            raise ValueError(f"Unexpected RPM payload entry: {line}")
    archive = temporary / "payload.cpio"
    with archive.open("wb") as stream:
        subprocess.run(["rpm2cpio", str(artifact)], stdout=stream, check=True)
    # Inspect the cpio stream before extraction to block traversal, symlinks or device nodes.
    validate_cpio(archive)
    extracted = temporary / "extracted"
    extracted.mkdir()
    with archive.open("rb") as stream:
        subprocess.run(["cpio", "-id", "--no-absolute-filenames"], stdin=stream, cwd=extracted, check=True)
    check_payload(stage, extracted)
    actual_requires = output("rpm", "-qp", "--requires", str(artifact)).splitlines()
    if not set(requires).issubset(actual_requires):
        raise ValueError("Missing RPM runtime dependencies")
    print("RPM smoke passed: metadata, dependency capabilities, payload contents, modes, owners and no scripts.")
    return artifact


def arch_package(temporary, stage, application_version, libraries):
    # pacman's letter suffix sorts below the final version; '_' sorts above it.
    core, prerelease, build = split_semver(application_version)
    pre_part = f"pre.{prerelease.replace('-', '.')}" if prerelease else ""
    build_part = f"+{build.replace('-', '.')}" if build else ""
    version = f"{core}{pre_part}{build_part}"
    depends = {"vulkan-icd-loader", "libglvnd", "libxkbcommon", "libxkbcommon-x11",
               "wayland", "libx11", "libxcursor", "libxi", "libxrandr", "dbus", "xdg-desktop-portal",
               "gst-plugins-good", "gst-plugins-base", "gst-plugin-pipewire"}
    # Resolve linked libraries to the native pacman package/version (ABI floor).
    for path in re.findall(r"(?:=>\s+|^\s*)(/\S+)", libraries, re.MULTILINE):
        owner = output("pacman", "-Qqo", path)
        name, installed_version = output("pacman", "-Q", owner).split()
        if name in {"zlib", "zlib-ng-compat"} or Path(path).name.startswith("libz.so"):
            depends.add("libz.so")
            continue
        depends.add(f"{name}>={installed_version}")
    if any(not re.fullmatch(r"[A-Za-z0-9@._+:>=-]+", item) for item in depends):
        raise ValueError("Invalid native Arch dependency metadata")
    (temporary / "PKGBUILD").write_text(
        f"pkgname=mashcord\npkgver='{version}'\npkgrel=1\n"
        "pkgdesc='Unofficial native Discord client'\n"
        f"arch=('{platform.machine()}')\nurl='https://github.com/ViceVerse-cz/MashCord'\n"
        "license=('MIT' 'Apache-2.0')\noptions=('!strip' '!debug' '!lto')\n"
        + "depends=(" + " ".join(f"'{item}'" for item in sorted(depends)) + ")\n"
        "optdepends=('gnome-keyring: OS keyring for saved logins (any Secret Service provider works)' "
        "'gst-plugins-bad: hardware screen encoding' 'gst-libav: inline video')\n"
        "package() { cp -a \"$startdir/payload/.\" \"$pkgdir/\"; }\n", encoding="utf-8")
    checked("makepkg", "--nodeps", "--noconfirm", cwd=temporary)
    artifact, = temporary.glob("mashcord-*.pkg.tar.*")
    archive = temporary / "payload.tar"
    with archive.open("wb") as stream:
        subprocess.run(["bsdtar", "-cf", "-", "--format=ustar", "@" + str(artifact)], stdout=stream, check=True)
    extracted = temporary / "extracted"
    extracted.mkdir()
    with tarfile.open(archive) as contents:
        pkginfo = contents.extractfile(".PKGINFO")
        if pkginfo is None:
            raise ValueError("Missing .PKGINFO in Arch archive")
        metadata = pkginfo.read(1024 * 1024).decode("utf-8")
        for item in ["pkgname = mashcord", f"pkgver = {version}-1", f"arch = {platform.machine()}",
                     *(f"depend = {dependency}" for dependency in depends)]:
            if item not in metadata.splitlines():
                raise ValueError(f"Missing Arch metadata: {item}")
        for member in contents:
            path = Path(member.name)
            if (path.is_absolute() or ".." in path.parts
                    or not (member.isfile() or member.isdir()) or member.uid or member.gid):
                raise ValueError(f"Unsafe Arch archive member: {member.name}")
            if member.name in {".PKGINFO", ".BUILDINFO", ".MTREE"}:
                continue
            expected_mode = 0o755 if member.isdir() or member.name == "usr/bin/mashcord" else 0o644
            if member.mode != expected_mode:
                raise ValueError(f"Incorrect Arch payload mode: {member.name}")
            contents.extract(member, extracted, filter="data")
    check_payload(stage, extracted)
    print("Arch smoke passed: metadata, dependency versions, payload contents, modes, owners and no scripts.")
    return artifact


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("staged_directory", type=Path)
    parser.add_argument("application_version")
    parser.add_argument("--format", choices=["deb", "rpm", "arch", "dir"], default="deb")
    arguments = parser.parse_args()
    _reject_symlink_components(arguments.staged_directory, label="package input")
    root = arguments.staged_directory.resolve()
    if arguments.format == "deb":
        package(root, arguments.application_version)
    else:
        native_package(root, arguments.application_version, arguments.format)
