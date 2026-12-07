"""Check offline preparation without downloading crates or touching a real toolchain."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import build


def clean_git_environment():
    return {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}


class PreparationTest(unittest.TestCase):
    def test_generate_flatpakref(self):
        ref = build.generate_flatpakref("https://example.com/flatpak/repo")
        self.assertIn("Name=cz.viceverse.mashcord", ref)
        self.assertIn("Url=https://example.com/flatpak/repo", ref)
        self.assertIn("RuntimeRepo=https://flathub.org/repo/flathub.flatpakrepo", ref)
        for bad in [
            "http://example.com/flatpak/repo",
            "https://example.com/repo\nIsRuntime=true",
            "https://user:secret@example.com/repo",
            "https://example.com/repo?token=1",
        ]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                build.generate_flatpakref(bad)

    def test_generate_flatpakref_rejects_empty_userinfo_query_fragment_and_invalid_port(self):
        for bad in [
            "https://:@example.org/repo",
            "https://example.org/repo?",
            "https://example.org/repo#",
            "https://example.org:notaport/repo",
        ]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                build.generate_flatpakref(bad)

    def test_prepare_rejects_dangling_symlink_destination(self):
        with tempfile.TemporaryDirectory() as directory:
            root, compiler, _ = self._create_repo_fixture(directory)
            escaped = Path(directory) / "escaped/new-dir"
            link = Path(directory) / "link"
            link.symlink_to(escaped)

            def command(*args, cwd=build.ROOT):
                if args[-2:] == ("--print", "sysroot"):
                    return str(compiler)
                if args[-1] == "--version":
                    return "rustc 1.99.1 (fixture)"
                return '[source.crates-io]\nreplace-with = "vendored-sources"\n[source.vendored-sources]\ndirectory = "cargo-vendor"'

            with patch.dict(os.environ, clean_git_environment(), clear=True), \
                    patch.object(sys, "argv", ["build.py", str(link), "--prepare-only"]), \
                    patch.object(build, "ROOT", root), \
                    patch.object(build.platform, "system", return_value="Linux"), \
                    patch.object(build, "output", side_effect=command):
                with self.assertRaises((ValueError, FileExistsError, SystemExit)) as ctx:
                    build.main()
                if isinstance(ctx.exception, SystemExit):
                    self.assertNotIn(ctx.exception.code, (None, 0))
            self.assertFalse(
                escaped.exists(),
                "build.main() must not follow a dangling symlink destination and create its target",
            )

    def test_locked_sources_and_exact_compiler_exclude_untracked_data(self):
        self.prepare_fixture()

    def test_tracked_symlink_is_rejected(self):
        self.prepare_fixture(symlink=True)

    def test_tracked_directory_replaced_by_symlink_is_rejected(self):
        self.prepare_fixture(dir_symlink=True)

    def test_manifest_rust_version_prefix_mismatch_is_rejected(self):
        self.prepare_fixture(manifest_version="1.99.10")

    def test_inherited_git_environment_cannot_modify_parent_checkout(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory) / "parent"
            parent.mkdir()
            clean_env = clean_git_environment()
            subprocess.run(["git", "init", "--quiet", str(parent)], check=True, env=clean_env)
            tracked = parent / "parent-tracked"
            tracked.write_text("parent source must remain unchanged")
            subprocess.run(["git", "add", "parent-tracked"], cwd=parent, check=True, env=clean_env)
            index = parent / ".git/index"
            before_index = index.read_bytes()
            before_source = tracked.read_bytes()

            root, compiler, _ = self._create_repo_fixture(directory)
            destination = Path(directory) / "prepared"

            inherited = {
                "GIT_DIR": str(parent / ".git"),
                "GIT_WORK_TREE": str(parent),
                "GIT_INDEX_FILE": str(index),
                "GIT_CONFIG_COUNT": "1",
                "GIT_CONFIG_KEY_0": "core.worktree",
                "GIT_CONFIG_VALUE_0": str(parent),
                "MASHCORD_FIXTURE_ENV": "retained",
            }
            original_output = subprocess.check_output
            seen_commands = []

            def checked_output(*args, **kwargs):
                self.assertEqual(os.environ.get("GIT_DIR"), str(parent / ".git"))
                cmd = tuple(args[0] if args else kwargs["args"])
                seen_commands.append(cmd)
                effective_env = os.environ if kwargs.get("env") is None else kwargs["env"]
                self.assertFalse(
                    any(key.startswith("GIT_") for key in effective_env),
                    f"subprocess.check_output({cmd!r}) must strip GIT_* from child env",
                )
                self.assertEqual(effective_env.get("MASHCORD_FIXTURE_ENV"), "retained")
                if cmd[-2:] == ("--print", "sysroot"):
                    return str(compiler) + "\n"
                if cmd[-1] == "--version":
                    return "rustc 1.99.1 (fixture)\n"
                if cmd == ("rustup", "run", "1.99.1", "cargo", "vendor", "--locked", "cargo-vendor"):
                    self.assertEqual(kwargs.get("cwd"), destination / "source")
                    return '[source.crates-io]\nreplace-with = "vendored-sources"\n[source.vendored-sources]\ndirectory = "cargo-vendor"\n'
                return original_output(*args, **kwargs)

            before_environment = dict(os.environ)
            with patch.dict(os.environ, inherited), \
                    patch.object(build, "ROOT", root), \
                    patch.object(build.platform, "system", return_value="Linux"), \
                    patch.object(subprocess, "check_output", side_effect=checked_output):
                polluted_environment = dict(os.environ)
                build.prepare(destination)
                self.assertEqual(dict(os.environ), polluted_environment)
            self.assertIn(("git", "ls-files", "--stage", "-z"), seen_commands)
            self.assertIn(
                ("rustup", "run", "1.99.1", "cargo", "vendor", "--locked", "cargo-vendor"),
                seen_commands,
            )
            self.assertEqual(dict(os.environ), before_environment)
            self.assertEqual(index.read_bytes(), before_index)
            self.assertEqual(tracked.read_bytes(), before_source)
            self.assertEqual({path.name for path in parent.iterdir()}, {".git", "parent-tracked"})

    def _create_repo_fixture(self, directory, symlink=False, dir_symlink=False, manifest_version=None):
        clean_env = clean_git_environment()
        root = Path(directory) / "repo"
        root.mkdir()
        (root / ".cargo").mkdir()
        (root / ".cargo/config.toml").write_text('[alias]\nxtask = "run -p xtask --"\n')
        (root / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.1"\n')
        (root / "Cargo.lock").write_text("locked fixture")
        (root / "private-untracked").write_text("must not copy")
        packaging = root / "packaging/flatpak"
        packaging.mkdir(parents=True)
        manifest = json.loads((build.ROOT / "packaging/flatpak/cz.viceverse.mashcord.json").read_text())
        if manifest_version is not None:
            manifest["modules"][0]["build-commands"][0] = (
                f'test "$(rustc --version | cut -d \' \' -f 2)" = {manifest_version}'
            )
        (packaging / "cz.viceverse.mashcord.json").write_text(json.dumps(manifest))
        subprocess.run(["git", "init", "--quiet", str(root)], check=True, env=clean_env)
        subprocess.run(
            ["git", "add", ".cargo/config.toml", "Cargo.lock", "rust-toolchain.toml",
             "packaging/flatpak/cz.viceverse.mashcord.json"],
            cwd=root,
            check=True,
            env=clean_env,
        )
        (packaging / "private-untracked").write_text("must not copy packaging secrets")
        initialized = root / "initialized-submodule"
        initialized.mkdir()
        subprocess.run(["git", "init", "--quiet", str(initialized)], check=True, env=clean_env)
        (initialized / "tracked-child").write_text("must not copy submodule content")
        subprocess.run(["git", "add", "tracked-child"], cwd=initialized, check=True, env=clean_env)
        subprocess.run(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
             "commit", "--quiet", "-m", "Synthetic submodule"],
            cwd=initialized,
            check=True,
            env=clean_env,
        )
        (initialized / "private-untracked").write_text("must not copy submodule secrets")
        commit = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=initialized, text=True, env=clean_env
        ).strip()
        for name in ["initialized-submodule", "uninitialized-submodule", "missing-submodule"]:
            subprocess.run(
                ["git", "update-index", "--add", "--cacheinfo", f"160000,{commit},{name}"],
                cwd=root,
                check=True,
                env=clean_env,
            )
        (root / "uninitialized-submodule").mkdir()
        if symlink:
            (root / "tracked-symlink").symlink_to("private-untracked")
            subprocess.run(["git", "add", "tracked-symlink"], cwd=root, check=True, env=clean_env)
        if dir_symlink:
            tracked_dir = root / "tracked-dir"
            tracked_dir.mkdir()
            (tracked_dir / "file.txt").write_text("tracked original")
            subprocess.run(["git", "add", "tracked-dir/file.txt"], cwd=root, check=True, env=clean_env)
            untracked_dir = root / "untracked-dir"
            untracked_dir.mkdir()
            (untracked_dir / "file.txt").write_text("must not copy via directory symlink")
            shutil.rmtree(tracked_dir)
            tracked_dir.symlink_to("untracked-dir")
        compiler = Path(directory) / "compiler"
        (compiler / "bin").mkdir(parents=True)
        (compiler / "bin/rustc").write_text("compiler fixture")
        return root, compiler, manifest

    def prepare_fixture(self, symlink=False, dir_symlink=False, manifest_version=None):
        with patch.dict(os.environ, clean_git_environment(), clear=True):
            self._prepare_fixture(symlink, dir_symlink, manifest_version)

    def _prepare_fixture(self, symlink, dir_symlink, manifest_version):
        with tempfile.TemporaryDirectory() as directory:
            root, compiler, manifest = self._create_repo_fixture(
                directory, symlink=symlink, dir_symlink=dir_symlink, manifest_version=manifest_version
            )
            destination = Path(directory) / "prepared"

            def command(*args, cwd=build.ROOT):
                if args[-2:] == ("--print", "sysroot"):
                    return str(compiler)
                if args[-1] == "--version":
                    return "rustc 1.99.1 (fixture)"
                self.assertEqual(args, ("rustup", "run", "1.99.1", "cargo", "vendor", "--locked", "cargo-vendor"))
                self.assertEqual(cwd, destination / "source")
                return '[source.crates-io]\nreplace-with = "vendored-sources"\n[source.vendored-sources]\ndirectory = "cargo-vendor"'

            with patch.object(build, "ROOT", root), patch.object(build.platform, "system", return_value="Linux"), \
                    patch.object(build, "output", side_effect=command):
                if symlink:
                    with self.assertRaisesRegex(ValueError, "Refusing symlink source: tracked-symlink"):
                        build.prepare(destination)
                    return
                if dir_symlink:
                    with self.assertRaisesRegex(ValueError, "symlink"):
                        build.prepare(destination)
                    self.assertFalse((destination / "source/tracked-dir/file.txt").exists())
                    return
                if manifest_version is not None:
                    with self.assertRaisesRegex(ValueError, "rust-toolchain.toml"):
                        build.prepare(destination)
                    return
                build.prepare(destination)
                with self.assertRaises(FileExistsError):
                    build.prepare(destination)
            source = destination / "source"
            self.assertFalse((source / "private-untracked").exists())
            self.assertFalse((source / "packaging/flatpak/private-untracked").exists())
            for name in ["initialized-submodule", "uninitialized-submodule", "missing-submodule"]:
                self.assertFalse((source / name).exists())
            self.assertEqual(json.loads((source / "packaging/flatpak/cz.viceverse.mashcord.json").read_text()), manifest)
            self.assertEqual((source / "Cargo.lock").read_text(), "locked fixture")
            self.assertTrue((source / "flatpak-rust/bin/rustc").is_file())
            config = (source / ".cargo/config.toml").read_text()
            self.assertIn('[alias]', config)
            self.assertIn('directory = "cargo-vendor"', config)
            self.assertEqual(json.loads((destination / "cz.viceverse.mashcord.json").read_text()), manifest)
