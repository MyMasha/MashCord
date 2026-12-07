"""Synthetic native package regression check; never launches MashCord or installs it."""

from pathlib import Path
import argparse
import shutil
import subprocess
import sys
import tempfile
import unittest

import package as packaging

FORMAT = "deb"
ARTIFACTS = None


class NativePackageTest(unittest.TestCase):
    def _stage_fixture(self, root):
        staged = root / "staged"
        staged.mkdir()
        shutil.copyfile("/bin/true", staged / "mashcord")
        for name in ["README.md", "LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md"]:
            (staged / name).write_text("synthetic package fixture\n")
        (staged / "docs").mkdir()
        for source in Path("docs").glob("*.md"):
            (staged / "docs" / source.name).write_text("synthetic documentation\n")
        (staged / "licenses").mkdir()
        for name in ["NotoSansCJK-LICENSE.txt", "NotoSansArabic-OFL.txt", "NotoSansMath-OFL.txt", "NotoSansSymbols2-OFL.txt", "Inter-OFL.txt",
                     "Bangers-OFL.txt", "BioRhyme-OFL.txt", "CherryBombOne-OFL.txt", "Chicle-OFL.txt",
                     "Compagnon-OFL.txt", "MuseoModerno-OFL.txt", "PixelifySans-OFL.txt", "Ribes-OFL.txt",
                     "Sinistre-OFL.txt", "ZillaSlab-OFL.txt", "PlaypenSans-OFL.txt", "Orbitron-OFL.txt",
                     "NewRocker-OFL.txt", "Kalam-OFL.txt",
                     "Twemoji-CC-BY-4.0.txt", "Unicode-LICENSE.txt", "Phosphor-Icons-MIT.txt", "Simple-Icons-CC0.txt"]:
            (staged / "licenses" / name).write_text("synthetic license\n")
        for name in ["licenses/files", "licenses/notifications", "licenses/login",
                     "licenses/voice", "licenses/audio", "licenses/dependencies", "source/hpke-rs"]:
            source = Path("vendor/hpke-rs") if name.startswith("source/") else Path("assets") / name
            shutil.copytree(source, staged / name)
        return staged

    def test_package_allowlist_and_corrupt_archive_detection(self):
        with tempfile.TemporaryDirectory(prefix="mashcord-debian-test-") as directory:
            root = Path(directory)
            staged = self._stage_fixture(root)
            for name in ["licenses/files", "licenses/notifications", "licenses/login",
                         "licenses/voice", "licenses/audio", "licenses/dependencies", "source/hpke-rs"]:
                (staged / name / "stale-nested.log").write_text("synthetic private marker\n")
            # Simulate a dirty dist directory: none of these belong to the archive.
            (staged / "voice").mkdir()
            (staged / "voice/stale.deb").write_text("old package")
            (staged / "debug.log").write_text("synthetic private marker")
            (staged / "docs/stale.log").write_text("synthetic private marker")
            (staged / "previous.deb").write_text("old package")
            if FORMAT != "deb":
                packaging.native_package(staged, "0.1.0-test", FORMAT)
                if FORMAT == "arch":
                    artifact, = staged.glob("*.pkg.tar.*")
                    metadata = packaging.output("bsdtar", "-xOf", str(artifact), ".PKGINFO")
                    self.assertIn("depend = gst-plugins-good", metadata.splitlines())
                    version = next(line.removeprefix("pkgver = ") for line in metadata.splitlines()
                                   if line.startswith("pkgver = "))
                    self.assertEqual(packaging.output("vercmp", version, "0.1.0-1"), "-1")
                if FORMAT == "rpm":
                    artifact, = staged.glob("*.rpm")
                    distro = packaging.platform.freedesktop_os_release()["ID"]
                    plugin = "gstreamer1-plugins-good" if distro == "fedora" else "gstreamer-plugins-good"
                    self.assertIn(plugin, packaging.output("rpm", "-qp", "--requires", str(artifact)).splitlines())
                if ARTIFACTS and FORMAT != "dir":
                    ARTIFACTS.mkdir(parents=True, exist_ok=True)
                    for artifact in staged.glob("*.rpm" if FORMAT == "rpm" else "*.pkg.tar.*"):
                        shutil.copyfile(artifact, ARTIFACTS / artifact.name)
                if FORMAT == "dir":
                    listing = "\n".join(packaging.payload_files(staged / "linux-root"))
                    for excluded in ["debug.log", "stale.log", "stale.deb", "previous.deb", "stale-nested.log"]:
                        self.assertNotIn(excluded, listing)
                    self.assertIn("licenses/voice/", listing)
                    with self.assertRaisesRegex(ValueError, "already exists"):
                        packaging.native_package(staged, "0.1.0-test", FORMAT)
                with self.assertRaisesRegex(ValueError, "semantic application version"):
                    packaging.native_package(staged, "0.1.0\nmalformed", FORMAT)
                (staged / "mashcord").write_bytes(b"MZ synthetic wrong architecture")
                with self.assertRaisesRegex(ValueError, "ELF executable"):
                    packaging.native_package(staged, "0.1.0", FORMAT)
                return
            packaging.package(staged, "0.1.0-test")
            artifact = next(staged.glob("mashcord_*.deb"))
            self.assertEqual(packaging.output("dpkg-deb", "--field", str(artifact), "Package"), "mashcord")
            self.assertIn("gstreamer1.0-plugins-good", packaging.output(
                "dpkg-deb", "--field", str(artifact), "Depends").split(", "))
            listing = packaging.output("dpkg-deb", "--contents", str(artifact))
            for excluded in ["debug.log", "stale.log", "stale.deb", "previous.deb", "stale-nested.log"]:
                self.assertNotIn(excluded, listing)
            self.assertNotIn("usr/share/doc/mashcord/docs/", listing)
            self.assertNotIn("source/hpke-rs/", listing)
            self.assertIn("licenses/dependencies/PROVENANCE.md", listing)
            self.assertIn("licenses/voice/", listing)
            # Preserve valid metadata while making the expected payload disagree.
            wrong_stage = root / "wrong-stage"
            wrong_stage.mkdir()
            check = root / "check"
            check.mkdir()
            with self.assertRaisesRegex(ValueError, "payload differs"):
                packaging.smoke(
                    artifact, wrong_stage, check, "0.1.0~test-1",
                    packaging.output("dpkg", "--print-architecture"),
                    packaging.output("dpkg-deb", "--field", str(artifact), "Depends"))
            (staged / "mashcord").write_bytes(b"MZ synthetic wrong architecture")
            with self.assertRaisesRegex(ValueError, "ELF executable"):
                packaging.package(staged, "0.1.0")

    def test_semver_build_metadata_does_not_emit_tilde_in_debian_version(self):
        if FORMAT != "deb":
            self.skipTest("Debian packaging check requires --format deb")
        with tempfile.TemporaryDirectory(prefix="mashcord-debian-semver-test-") as directory:
            staged = self._stage_fixture(Path(directory))
            packaging.package(staged, "1.0.0+build-1")
            artifact, = staged.glob("mashcord_*.deb")
            deb_version = packaging.output("dpkg-deb", "--field", str(artifact), "Version")
            self.assertNotIn(
                "~",
                deb_version,
                f"SemVer build metadata hyphen must not become '~' in Debian Version: {deb_version!r}",
            )
            self.assertTrue(deb_version.startswith("1.0.0"), deb_version)

    def test_validate_cpio_rejects_negative_filesize_and_namesize(self):
        def make_header(mode=b"000081a4", filesize=b"00000000", namesize=b"00000002"):
            header = (
                b"070701"
                + b"00000000"
                + mode
                + b"00000000" * 4
                + filesize
                + b"00000000" * 4
                + namesize
                + b"00000000"
            )
            self.assertEqual(len(header), 110)
            return header

        with tempfile.TemporaryDirectory(prefix="mashcord-cpio-test-") as directory:
            root = Path(directory)
            loop_archive = root / "negative-filesize.cpio"
            loop_payload = make_header(filesize=b" -000070", namesize=b"00000002") + b"a\x00"
            self.assertEqual(len(loop_payload), 112)
            loop_archive.write_bytes(loop_payload)

            probe = (
                "from pathlib import Path\n"
                "import sys\n"
                "import package\n"
                "try:\n"
                "    package.validate_cpio(Path(sys.argv[1]))\n"
                "except ValueError as exc:\n"
                "    print(exc)\n"
                "    sys.exit(0)\n"
                "sys.exit(2)\n"
            )
            try:
                res = subprocess.run(
                    [sys.executable, "-c", probe, str(loop_archive)],
                    cwd=Path(__file__).resolve().parent,
                    capture_output=True,
                    text=True,
                    timeout=2,
                )
            except subprocess.TimeoutExpired:
                self.fail("validate_cpio hung in an infinite loop on negative filesize")
            self.assertEqual(
                res.returncode,
                0,
                f"Expected ValueError from validate_cpio on negative filesize: stdout={res.stdout!r} stderr={res.stderr!r}",
            )

            neg_name_archive = root / "negative-namesize.cpio"
            neg_name_archive.write_bytes(make_header(namesize=b"      -1") + b"A" * 65536)
            with self.assertRaisesRegex(ValueError, r"^Malformed RPM cpio header$"):
                packaging.validate_cpio(neg_name_archive)

    def test_stage_payload_rejects_symlinked_licenses_directory(self):
        with tempfile.TemporaryDirectory(prefix="mashcord-symlink-licenses-test-") as directory:
            root = Path(directory)
            staged = self._stage_fixture(root)
            external_licenses = root / "external-licenses"
            shutil.move(str(staged / "licenses"), str(external_licenses))
            (staged / "licenses").symlink_to(external_licenses)
            out = root / "out"
            with self.assertRaises(ValueError):
                packaging.stage_payload(staged, out)
            self.assertFalse((out / "usr/share/doc/mashcord/licenses/Inter-OFL.txt").exists())

    def test_copy_and_stage_payload_reject_symlinked_destination_ancestors(self):
        with tempfile.TemporaryDirectory(prefix="mashcord-symlink-dest-test-") as directory:
            root = Path(directory)
            victim = root / "victim"
            victim.mkdir()
            link = root / "link"
            link.symlink_to(victim)

            src = root / "src.txt"
            src.write_text("synthetic payload\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "Refusing symlink"):
                packaging.copy(src, link / "sub" / "out.txt")
            self.assertEqual(list(victim.iterdir()), [])

            dist = self._stage_fixture(root)
            stage_with_symlinked_usr = root / "stage"
            stage_with_symlinked_usr.mkdir()
            (stage_with_symlinked_usr / "usr").symlink_to(victim)
            with self.assertRaisesRegex(ValueError, "Refusing symlink"):
                packaging.stage_payload(dist, stage_with_symlinked_usr)
            self.assertEqual(list(victim.iterdir()), [])

            linked_dist = root / "linked-staged"
            linked_dist.symlink_to(dist)
            script = Path(__file__).resolve().parent / "package.py"
            for candidate in (linked_dist, link / "staged"):
                with self.subTest(staged_directory=candidate):
                    res = subprocess.run(
                        [sys.executable, str(script), str(candidate), "0.1.0", "--format", "dir"],
                        capture_output=True,
                        text=True,
                        timeout=15,
                    )
                    self.assertNotEqual(res.returncode, 0)
                    self.assertIn("Refusing symlink", res.stderr)
            self.assertFalse((dist / "linux-root").exists())
            self.assertEqual(list(victim.iterdir()), [])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--format", choices=["deb", "rpm", "arch", "dir"], default="deb")
    parser.add_argument("--artifacts", type=Path, help="Retain synthetic packages for repository checks")
    args, remaining = parser.parse_known_args()
    FORMAT = args.format
    ARTIFACTS = args.artifacts
    unittest.main(argv=[__file__, *remaining])
