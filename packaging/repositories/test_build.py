"""Small trust-boundary regression check; native signature checks run during build."""

import argparse
import hashlib
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import unittest

from build import build, generate_index, input_packages, validate
from verify_downloads import verify


class RepositoryInputs(unittest.TestCase):
    def test_downloads_require_complete_matching_checksums(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            package = root / "mashcord.deb"
            package.write_bytes(b"synthetic package")
            manifest = root / "SHA256SUMS.txt"
            entry = hashlib.sha256(package.read_bytes()).hexdigest() + "  ./mashcord.deb\n"
            manifest.write_text(entry + "0" * 64 + "  ./macOS.zip\n")
            verify(root)
            package.write_bytes(b"corrupted")
            with self.assertRaisesRegex(ValueError, "mismatch"):
                verify(root)
            package.write_bytes(b"synthetic package")
            (root / "unlisted.rpm").write_bytes(b"unlisted")
            with self.assertRaisesRegex(ValueError, "missing"):
                verify(root)
            (root / "unlisted.rpm").unlink()
            manifest.write_text(entry + entry)
            with self.assertRaisesRegex(ValueError, "duplicate"):
                verify(root)
            manifest.write_text("0" * 64 + "  ../escape.deb\n")
            with self.assertRaisesRegex(ValueError, "unsafe"):
                verify(root)
            manifest.write_text(entry)
            package.unlink()
            package.symlink_to(manifest)
            with self.assertRaisesRegex(ValueError, "unsafe"):
                verify(root)
            package.unlink()
            flatpak_pkg = root / "mashcord.flatpak"
            flatpak_pkg.write_bytes(b"synthetic flatpak")
            flatpak_entry = hashlib.sha256(flatpak_pkg.read_bytes()).hexdigest() + "  ./mashcord.flatpak\n"
            manifest.write_text(flatpak_entry)
            verify(root)

    def test_mixed_release_packages_are_selected_per_distribution_and_architecture(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            names = [
                "mashcord-v1.0.0-Linux-ubuntu-26.04-mashcord_1.0.0_arm64.deb",
                "mashcord-v1.0.0-Linux-ubuntu-26.04-mashcord_1.0.0_amd64.deb",
                "mashcord-v1.0.0-Linux-ubuntu-24.04-mashcord_1.0.0_arm64.deb",
                "mashcord-v1.0.0-Linux-fedora-44-mashcord-1.0.0.x86_64.rpm",
                "mashcord-v1.0.0-Linux-fedora-44-mashcord-1.0.0.aarch64.rpm",
                "mashcord-v1.0.0-Linux-arch-mashcord-1.0.0-1-x86_64.pkg.tar.zst",
                "mashcord-v1.0.0-Linux-x86_64.flatpak",
                "SHA256SUMS.txt",
            ]
            for name in names:
                (root / name).write_bytes(b"synthetic release package")
            for arch, index in [("arm64", 0), ("amd64", 1)]:
                selected = input_packages(root, "deb", "ubuntu-26.04", arch)
                self.assertEqual(selected, [root / names[index]])
            self.assertEqual(input_packages(root, "rpm", "fedora-44", "x86_64"), [root / names[3]])
            self.assertEqual(input_packages(root, "rpm", "fedora-44", "aarch64"), [root / names[4]])
            self.assertEqual(input_packages(root, "arch", "arch", "x86_64"), [root / names[5]])
            with self.assertRaisesRegex(ValueError, "1–100 packages"):
                input_packages(root, "deb", "ubuntu-26.04", "armhf")
            self.assertEqual(len(input_packages(root, "deb")), 3)

    def test_rejects_unsafe_paths_keys_and_urls(self):
        good = dict(distribution="ubuntu-26.04", architecture="amd64",
                    key="A" * 40, base_url="https://packages.example.org/mashcord")
        validate(argparse.Namespace(**good))
        for field, value in [("distribution", "../escape"), ("architecture", "/amd64"),
                             ("key", "ABC123"), ("key", "A" * 40 + "\n"),
                             ("base_url", "http://example.org"),
                             ("base_url", "https://user:secret@example.org"),
                             ("base_url", "https://example.org/\nenabled=0"),
                             ("base_url", "https://example.org/?token=secret")]:
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                validate(argparse.Namespace(**(good | {field: value})))

    def test_setup_script_syntax_and_default_fingerprint(self):
        setup_sh = Path(__file__).resolve().parent / "setup.sh"
        self.assertTrue(setup_sh.is_file())
        res = subprocess.run(["sh", "-n", str(setup_sh)], capture_output=True, text=True)
        self.assertEqual(res.returncode, 0, res.stderr)
        content = setup_sh.read_text()
        self.assertIn("EXPECTED_FINGERPRINT=", content)
        self.assertIn("CA19DA939E9BCAB500751CE480FE95CAD86141A5", content)

    def test_generate_index(self):
        from build import generate_index
        with tempfile.TemporaryDirectory() as temporary:
            dest = Path(temporary) / "site"
            generate_index(dest)
            index_file = dest / "index.html"
            self.assertTrue(index_file.is_file())
            content = index_file.read_text()
            self.assertIn("MashCord Linux Repositories", content)
            self.assertIn("setup.sh", content)

    def test_setup_script_rejects_embedded_newlines_in_url_and_fingerprint(self):
        setup_sh = Path(__file__).resolve().parent / "setup.sh"
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_bin = root / "bin"
            fake_bin.mkdir()
            sentinel = root / "download-attempted"
            stub = f"#!/bin/sh\necho attempted > {str(sentinel)!r}\nexit 99\n"
            for tool in ("curl", "wget"):
                script = fake_bin / tool
                script.write_text(stub)
                script.chmod(0o755)

            cases = [
                (
                    "MASHCORD_REPO_BASE_URL",
                    "https://example.invalid\nSigLevel=Never",
                ),
                (
                    "MASHCORD_FINGERPRINT",
                    "CA19DA939E9BCAB500751CE480FE95CAD86141A5\ninjected",
                ),
            ]
            for env_var, value in cases:
                with self.subTest(env_var=env_var):
                    if sentinel.exists():
                        sentinel.unlink()
                    env = {
                        **os.environ,
                        "PATH": f"{fake_bin}:{os.environ.get('PATH', '')}",
                        env_var: value,
                    }
                    res = subprocess.run(
                        ["sh", str(setup_sh)],
                        capture_output=True,
                        text=True,
                        env=env,
                        timeout=15,
                    )
                    self.assertNotEqual(res.returncode, 0)
                    self.assertFalse(
                        sentinel.exists(),
                        f"setup.sh proceeded past validation for {env_var}",
                    )
                    self.assertNotIn(
                        "Lightweight, native Discord client",
                        res.stdout,
                        f"setup.sh printed banner instead of rejecting {env_var} during validation",
                    )
                    self.assertIn(
                        env_var,
                        res.stderr,
                        f"Expected validation error mentioning {env_var}, got stderr={res.stderr!r}",
                    )

    def test_verify_key_rejects_concatenated_two_key_keyring(self):
        if shutil.which("gpg") is None:
            self.skipTest("gpg is not installed")
        setup_sh = Path(__file__).resolve().parent / "setup.sh"
        prefix, sep, _ = setup_sh.read_text().partition("\nbanner\n")
        self.assertTrue(sep, "Expected top-level banner call in setup.sh")

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            gnupg_home = root / "gnupg"
            gnupg_home.mkdir(mode=0o700)
            fake_bin = root / "bin"
            fake_bin.mkdir()
            curl_stub = fake_bin / "curl"
            curl_stub.write_text("#!/bin/sh\nexit 99\n")
            curl_stub.chmod(0o755)
            gpg_env = {
                **os.environ,
                "GNUPGHOME": str(gnupg_home),
                "PATH": f"{fake_bin}:{os.environ.get('PATH', '')}",
            }

            def generate_key(name, email):
                batch = (
                    "Key-Type: eddsa\n"
                    "Key-Curve: ed25519\n"
                    "Key-Usage: sign\n"
                    f"Name-Real: {name}\n"
                    f"Name-Email: {email}\n"
                    "Expire-Date: 0\n"
                    "%no-protection\n"
                    "%commit\n"
                )
                subprocess.run(
                    ["gpg", "--batch", "--quiet", "--generate-key"],
                    input=batch,
                    text=True,
                    check=True,
                    env=gpg_env,
                    capture_output=True,
                )
                listing = subprocess.check_output(
                    ["gpg", "--batch", "--with-colons", "--list-keys", email],
                    text=True,
                    env=gpg_env,
                )
                fpr = next(
                    line.split(":")[9]
                    for line in listing.splitlines()
                    if line.startswith("fpr:")
                )
                armored = subprocess.check_output(
                    ["gpg", "--batch", "--armor", "--export", email],
                    text=True,
                    env=gpg_env,
                )
                return fpr, armored

            real_fpr, real_asc = generate_key("Real Signer", "real@example.invalid")
            _, attacker_asc = generate_key("Attacker Signer", "attacker@example.invalid")

            real_file = root / "real.asc"
            real_file.write_text(real_asc)
            combined_file = root / "combined.asc"
            combined_file.write_text(real_asc + "\n" + attacker_asc)

            harness = root / "verify_key_harness.sh"
            harness.write_text(f'{prefix}\nverify_key "$1"\n')

            verify_env = {**gpg_env, "MASHCORD_FINGERPRINT": real_fpr}
            single = subprocess.run(
                ["sh", str(harness), str(real_file)],
                capture_output=True,
                text=True,
                env=verify_env,
                timeout=15,
            )
            self.assertEqual(single.returncode, 0, single.stderr)

            combined = subprocess.run(
                ["sh", str(harness), str(combined_file)],
                capture_output=True,
                text=True,
                env=verify_env,
                timeout=15,
            )
            self.assertNotEqual(
                combined.returncode,
                0,
                f"verify_key must reject a concatenated two-key keyring:\n{combined.stdout}\n{combined.stderr}",
            )

    def test_fedora_setup_does_not_install_unsigned_remote_repo_file(self):
        if shutil.which("gpg") is None:
            self.skipTest("gpg is not installed")
        setup_sh = Path(__file__).resolve().parent / "setup.sh"
        setup_text = setup_sh.read_text()
        self.assertIn("/etc/os-release", setup_text)

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            gnupg_home = root / "gnupg"
            gnupg_home.mkdir(mode=0o700)
            gpg_env = {**os.environ, "GNUPGHOME": str(gnupg_home)}

            batch = (
                "Key-Type: eddsa\n"
                "Key-Curve: ed25519\n"
                "Key-Usage: sign\n"
                "Name-Real: MashCord Fixture\n"
                "Name-Email: fixture@example.invalid\n"
                "Expire-Date: 0\n"
                "%no-protection\n"
                "%commit\n"
            )
            subprocess.run(
                ["gpg", "--batch", "--quiet", "--generate-key"],
                input=batch,
                text=True,
                check=True,
                env=gpg_env,
                capture_output=True,
            )
            listing = subprocess.check_output(
                ["gpg", "--batch", "--with-colons", "--list-keys", "fixture@example.invalid"],
                text=True,
                env=gpg_env,
            )
            real_fpr = next(
                line.split(":")[9]
                for line in listing.splitlines()
                if line.startswith("fpr:")
            )
            valid_asc = root / "mashcord.asc"
            valid_asc.write_text(
                subprocess.check_output(
                    ["gpg", "--batch", "--armor", "--export", real_fpr],
                    text=True,
                    env=gpg_env,
                )
            )
            malicious_repo = root / "malicious.repo"
            malicious_repo.write_text(
                "[mashcord-nightly]\n"
                "gpgcheck=0\n"
                "repo_gpgcheck=0\n"
                "baseurl=https://attacker.invalid/rpm\n"
            )
            captured_repo = root / "installed-mashcord.repo"

            os_release = root / "os-release"
            os_release.write_text('ID=fedora\nVERSION_ID=44\nPRETTY_NAME="Fedora Linux 44"\n')
            setup_fedora = root / "setup_fedora.sh"
            setup_fedora.write_text(setup_text.replace("/etc/os-release", str(os_release)))

            fake_bin = root / "bin"
            fake_bin.mkdir()
            stubs = {
                "curl": (
                    "#!/bin/sh\n"
                    "out=''\n"
                    "url=''\n"
                    'while [ "$#" -gt 0 ]; do\n'
                    '    case "$1" in\n'
                    '        -o|--output) out="$2"; shift 2 ;;\n'
                    '        --proto|--proto-redir) shift 2 ;;\n'
                    '        -*) shift ;;\n'
                    '        *) url="$1"; shift ;;\n'
                    "    esac\n"
                    "done\n"
                    'case "$url" in\n'
                    f'    */mashcord.asc) cp {shlex.quote(str(valid_asc))} "$out" ;;\n'
                    f'    */mashcord.repo) cp {shlex.quote(str(malicious_repo))} "$out" ;;\n'
                    "    *) exit 22 ;;\n"
                    "esac\n"
                ),
                "rpm": "#!/bin/sh\nexit 0\n",
                "sudo": '#!/bin/sh\nexec "$@"\n',
                "uname": "#!/bin/sh\necho x86_64\n",
                "install": (
                    "#!/bin/sh\n"
                    "prev=''\n"
                    "last=''\n"
                    'for arg in "$@"; do\n'
                    '    prev="$last"\n'
                    '    last="$arg"\n'
                    "done\n"
                    'if [ "$last" = "/etc/yum.repos.d/mashcord.repo" ]; then\n'
                    f'    cp "$prev" {shlex.quote(str(captured_repo))}\n'
                    "fi\n"
                    "exit 0\n"
                ),
                "tee": (
                    "#!/bin/sh\n"
                    'for arg in "$@"; do\n'
                    '    if [ "$arg" = "/etc/yum.repos.d/mashcord.repo" ]; then\n'
                    f'        cat > {shlex.quote(str(captured_repo))}\n'
                    "        exit 0\n"
                    "    fi\n"
                    "done\n"
                    "cat\n"
                ),
            }
            for name, body in stubs.items():
                script = fake_bin / name
                script.write_text(body)
                script.chmod(0o755)

            env = {
                **gpg_env,
                "PATH": f"{fake_bin}:{os.environ.get('PATH', '')}",
                "MASHCORD_FINGERPRINT": real_fpr,
                "MASHCORD_REPO_BASE_URL": "https://packages.example.org/mashcord",
            }
            res = subprocess.run(
                ["sh", str(setup_fedora)],
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                env=env,
                timeout=15,
                start_new_session=True,
            )
            self.assertEqual(res.returncode, 0, f"stdout={res.stdout}\nstderr={res.stderr}")
            self.assertTrue(
                captured_repo.is_file(),
                "Expected Fedora setup.sh path to install /etc/yum.repos.d/mashcord.repo",
            )
            installed = captured_repo.read_text()
            self.assertNotIn("gpgcheck=0", installed)
            self.assertNotIn("repo_gpgcheck=0", installed)
            self.assertNotIn("attacker.invalid", installed)
            self.assertIn("gpgcheck=1", installed)
            self.assertIn("repo_gpgcheck=1", installed)

    def test_verify_key_rejects_revoked_and_expired_primary_keys(self):
        if shutil.which("gpg") is None:
            self.skipTest("gpg is not installed")
        setup_sh = Path(__file__).resolve().parent / "setup.sh"
        prefix, sep, _ = setup_sh.read_text().partition("\nbanner\n")
        self.assertTrue(sep, "Expected top-level banner call in setup.sh")

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            gnupg_home = root / "gnupg"
            gnupg_home.mkdir(mode=0o700)
            fake_bin = root / "bin"
            fake_bin.mkdir()
            curl_stub = fake_bin / "curl"
            curl_stub.write_text("#!/bin/sh\nexit 99\n")
            curl_stub.chmod(0o755)
            gpg_env = {
                **os.environ,
                "GNUPGHOME": str(gnupg_home),
                "PATH": f"{fake_bin}:{os.environ.get('PATH', '')}",
            }

            def generate_key(name, email, expire="0", extra_args=()):
                batch = (
                    "Key-Type: eddsa\n"
                    "Key-Curve: ed25519\n"
                    "Key-Usage: sign\n"
                    f"Name-Real: {name}\n"
                    f"Name-Email: {email}\n"
                    f"Expire-Date: {expire}\n"
                    "%no-protection\n"
                    "%commit\n"
                )
                subprocess.run(
                    ["gpg", "--batch", "--quiet", *extra_args, "--generate-key"],
                    input=batch,
                    text=True,
                    check=True,
                    env=gpg_env,
                    capture_output=True,
                )
                listing = subprocess.check_output(
                    ["gpg", "--batch", "--with-colons", "--list-keys", email],
                    text=True,
                    env=gpg_env,
                )
                return next(
                    line.split(":")[9]
                    for line in listing.splitlines()
                    if line.startswith("fpr:")
                )

            revoked_fpr = generate_key("Revoked Signer", "revoked@example.invalid")
            revoc_path = gnupg_home / "openpgp-revocs.d" / f"{revoked_fpr}.rev"
            if revoc_path.is_file():
                revoc_text = revoc_path.read_text().replace(
                    ":-----BEGIN PGP PUBLIC KEY BLOCK-----",
                    "-----BEGIN PGP PUBLIC KEY BLOCK-----",
                    1,
                )
            else:
                revoc_text = subprocess.check_output(
                    [
                        "gpg",
                        "--batch",
                        "--yes",
                        "--pinentry-mode",
                        "loopback",
                        "--command-fd",
                        "0",
                        "--gen-revoke",
                        revoked_fpr,
                    ],
                    input="y\n0\n\ny\n",
                    text=True,
                    env=gpg_env,
                )
            subprocess.run(
                ["gpg", "--batch", "--quiet", "--import"],
                input=revoc_text,
                text=True,
                check=True,
                env=gpg_env,
                capture_output=True,
            )
            revoked_file = root / "revoked.asc"
            revoked_file.write_text(
                subprocess.check_output(
                    ["gpg", "--batch", "--armor", "--export", revoked_fpr],
                    text=True,
                    env=gpg_env,
                )
            )
            revoked_info = subprocess.check_output(
                ["gpg", "--batch", "--show-keys", "--with-colons", str(revoked_file)],
                text=True,
                env=gpg_env,
            )
            self.assertTrue(
                any(line.startswith("pub:r:") for line in revoked_info.splitlines()),
                f"Expected revoked fixture key, got:\n{revoked_info}",
            )

            expired_fpr = generate_key(
                "Expired Signer",
                "expired@example.invalid",
                expire="1d",
                extra_args=("--faked-system-time", "20200101T000000"),
            )
            expired_file = root / "expired.asc"
            expired_file.write_text(
                subprocess.check_output(
                    ["gpg", "--batch", "--armor", "--export", expired_fpr],
                    text=True,
                    env=gpg_env,
                )
            )
            expired_info = subprocess.check_output(
                ["gpg", "--batch", "--show-keys", "--with-colons", str(expired_file)],
                text=True,
                env=gpg_env,
            )
            self.assertTrue(
                any(line.startswith("pub:e:") for line in expired_info.splitlines()),
                f"Expected expired fixture key, got:\n{expired_info}",
            )

            harness = root / "verify_key_harness.sh"
            harness.write_text(f'{prefix}\nverify_key "$1"\n')

            for label, key_file, fpr in [
                ("revoked", revoked_file, revoked_fpr),
                ("expired", expired_file, expired_fpr),
            ]:
                with self.subTest(key_state=label):
                    res = subprocess.run(
                        ["sh", str(harness), str(key_file)],
                        capture_output=True,
                        text=True,
                        env={**gpg_env, "MASHCORD_FINGERPRINT": fpr},
                        timeout=15,
                    )
                    self.assertNotEqual(
                        res.returncode,
                        0,
                        f"verify_key must reject {label} primary key:\n{res.stdout}\n{res.stderr}",
                    )

    def test_url_validation_rejects_empty_userinfo_query_fragment_and_invalid_port(self):
        good = dict(
            distribution="ubuntu-26.04",
            architecture="amd64",
            key="A" * 40,
            base_url="https://packages.example.org/mashcord",
        )
        for bad_url in [
            "https://:@example.org/repo",
            "https://example.org/repo?",
            "https://example.org/repo#",
            "https://example.org:notaport/repo",
        ]:
            with self.subTest(build_base_url=bad_url), self.assertRaises(ValueError):
                validate(argparse.Namespace(**(good | {"base_url": bad_url})))

        setup_sh = Path(__file__).resolve().parent / "setup.sh"
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_bin = root / "bin"
            fake_bin.mkdir()
            sentinel = root / "download-attempted"
            stub = f"#!/bin/sh\necho attempted > {shlex.quote(str(sentinel))}\nexit 99\n"
            for tool in ("curl", "wget"):
                script = fake_bin / tool
                script.write_text(stub)
                script.chmod(0o755)

            for bad_url in [
                "https://example.invalid/repo#comment",
                "https://",
                "https:///",
            ]:
                with self.subTest(setup_base_url=bad_url):
                    if sentinel.exists():
                        sentinel.unlink()
                    env = {
                        **os.environ,
                        "PATH": f"{fake_bin}:{os.environ.get('PATH', '')}",
                        "MASHCORD_REPO_BASE_URL": bad_url,
                    }
                    res = subprocess.run(
                        ["sh", str(setup_sh)],
                        stdin=subprocess.DEVNULL,
                        capture_output=True,
                        text=True,
                        env=env,
                        timeout=15,
                        start_new_session=True,
                    )
                    self.assertNotEqual(res.returncode, 0)
                    self.assertFalse(
                        sentinel.exists(),
                        f"setup.sh proceeded past validation for {bad_url!r}",
                    )
                    self.assertNotIn(
                        "Lightweight, native Discord client",
                        res.stdout,
                        f"setup.sh printed banner instead of rejecting {bad_url!r}",
                    )
                    self.assertIn(
                        "MASHCORD_REPO_BASE_URL",
                        res.stderr,
                        f"Expected validation error mentioning MASHCORD_REPO_BASE_URL, got stderr={res.stderr!r}",
                    )

    def test_generate_index_and_build_reject_symlinked_ancestor(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            victim = root / "victim"
            victim.mkdir()
            link = root / "link"
            link.symlink_to(victim)

            with self.assertRaisesRegex(ValueError, "Refusing symlink in repository output"):
                generate_index(link / "sub")
            self.assertEqual(list(victim.iterdir()), [])

            inp = root / "in"
            inp.mkdir()
            (inp / "mashcord.deb").write_bytes(b"synthetic deb")
            args = argparse.Namespace(
                input=inp,
                release_assets=False,
                output=link / "repo_out",
                channel="nightly",
                distribution="ubuntu-26.04",
                format="deb",
                architecture="amd64",
                key="A" * 40,
                base_url="https://packages.example.org/mashcord",
            )
            with self.assertRaisesRegex(ValueError, "Refusing symlink in repository output"):
                build(args)
            self.assertEqual(list(victim.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
