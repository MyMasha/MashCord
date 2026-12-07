// A cached xtask must operate on its invocation workspace, not its compilation checkout.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const repo = path.resolve(__dirname, '..');
const binary = path.resolve(process.env.CARGO_TARGET_DIR || path.join(repo, 'target'),
  'debug', process.platform === 'win32' ? 'xtask.exe' : 'xtask');
assert.ok(fs.existsSync(binary), 'Build xtask first (cargo xtask check)');
const parent = fs.realpathSync(os.tmpdir());
function withFixture(fn) {
  const dir = fs.mkdtempSync(path.join(parent, 'mashcord-xtask-workspace-'));
  try {
    return fn(dir);
  } finally {
    assert.equal(path.dirname(fs.realpathSync(dir)), parent);
    fs.rmSync(dir, { recursive: true });
  }
}
function writeBaselineWorkspace(root, extraDependencies = '') {
  fs.mkdirSync(path.join(root, 'src'), { recursive: true });
  fs.mkdirSync(path.join(root, 'apps/desktop/src'), { recursive: true });
  fs.mkdirSync(path.join(root, 'crates/platform/src'), { recursive: true });
  fs.writeFileSync(path.join(root, 'Cargo.toml'),
    '[workspace]\nexclude = ["vendor"]\n'
    + '[package]\nname = "mashcord-xtask-fixture"\nversion = "0.0.0"\nedition = "2021"\nlicense = "MIT"\n'
    + extraDependencies);
  fs.writeFileSync(path.join(root, 'src/lib.rs'), '');
  fs.writeFileSync(path.join(root, 'apps/desktop/src/main.rs'),
    'struct Options { persist_window: bool }\n'
    + 'fn options() -> Options { Options { persist_window: false } }\n'
    + 'struct App;\n'
    + 'impl App { fn persist_egui_memory(&self) -> bool { false } }\n');
  fs.writeFileSync(path.join(root, 'crates/platform/src/lib.rs'),
    'fn open_webview(builder: Builder) -> Builder { builder.with_incognito(true) }\n');
  fs.writeFileSync(path.join(root, 'crates/platform/src/login_linux.rs'),
    'fn open_linux_login() {\n'
    + '\tlet session = webkit6::NetworkSession::new_ephemeral();\n'
    + '\tsession.set_persistent_credential_storage_enabled(false);\n'
    + '}\n');
}
function run(program, args, cwd) {
  const result = spawnSync(program, args, {
    cwd, encoding: 'utf8', windowsHide: true, timeout: 30000, maxBuffer: 1024 * 1024,
    env: { ...process.env, CARGO_NET_OFFLINE: 'true' },
  });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  return { status: result.status, output: `${result.stdout}\n${result.stderr}` };
}

withFixture((fixture) => {
  fs.mkdirSync(path.join(fixture, 'src'));
  fs.mkdirSync(path.join(fixture, 'apps/desktop/src'), { recursive: true });
  fs.writeFileSync(path.join(fixture, 'Cargo.toml'),
    '[workspace]\n[package]\nname="mashcord-xtask-fixture"\nversion="0.0.0"\nedition="2021"\nlicense="MIT"\n');
  fs.writeFileSync(path.join(fixture, 'src/lib.rs'), '');
  fs.writeFileSync(path.join(fixture, 'apps/desktop/src/main.rs'), '// Missing persistence controls\n');
  const lock = run('cargo', ['generate-lockfile', '--offline'], fixture);
  assert.equal(lock.status, 0, lock.output);
  // Invoke the SAME binary from a nested directory in a different workspace.
  const checked = run(binary, ['policy'], path.join(fixture, 'src'));
  assert.equal(checked.status, 1, checked.output);
  assert.match(checked.output, /Native persistence controls changed/);
  console.log('Cached xtask selects the invocation workspace: passed');
});

// Vendored path dependency `vendor/egui/eframe` omits `#eframe@` under RFC 3452 PackageId.
withFixture((fixture) => {
  writeBaselineWorkspace(
    fixture,
    '\n[dependencies]\neframe = { path = "vendor/egui/eframe", features = ["persistence"] }\n'
  );
  fs.mkdirSync(path.join(fixture, 'vendor/egui/eframe/src'), { recursive: true });
  fs.writeFileSync(path.join(fixture, 'vendor/egui/eframe/Cargo.toml'),
    '[package]\nname = "eframe"\nversion = "0.31.1"\nedition = "2021"\nlicense = "MIT"\n'
    + '[features]\npersistence = []\n');
  fs.writeFileSync(path.join(fixture, 'vendor/egui/eframe/src/lib.rs'), '');
  const lock = run('cargo', ['generate-lockfile', '--offline'], fixture);
  assert.equal(lock.status, 0, lock.output);
  const checked = run(binary, ['policy'], fixture);
  assert.notEqual(checked.status, 0, `Expected vendored eframe persistence to be rejected:\n${checked.output}`);
  assert.match(checked.output, /persistence/i);
  console.log('xtask policy rejects vendored eframe persistence: passed');
});

// Policy must reject unexpected CLI arguments, cookie_store syntax bypasses, and non-ephemeral Linux login.
withFixture((fixture) => {
  writeBaselineWorkspace(fixture);
  const lock = run('cargo', ['generate-lockfile', '--offline'], fixture);
  assert.equal(lock.status, 0, lock.output);

  const baseline = run(binary, ['policy'], fixture);
  assert.equal(baseline.status, 0, baseline.output);

  const unexpectedArg = run(binary, ['policy', '--unexpected-arg'], fixture);
  assert.notEqual(
    unexpectedArg.status,
    0,
    `Expected unexpected policy argument to be rejected:\n${unexpectedArg.output}`
  );

  const rogueDir = path.join(fixture, 'crates/rogue/src');
  const rogueFile = path.join(rogueDir, 'lib.rs');
  fs.mkdirSync(rogueDir, { recursive: true });

  fs.writeFileSync(rogueFile,
    'fn leak(builder: wreq::ClientBuilder) -> wreq::ClientBuilder {\n'
    + '\tbuilder . cookie_store (true)\n'
    + '}\n');
  const splitCookie = run(binary, ['policy'], fixture);
  assert.notEqual(
    splitCookie.status,
    0,
    `Expected whitespace-split .cookie_store(true) to be rejected:\n${splitCookie.output}`
  );
  assert.match(splitCookie.output, /cookie/i);

  fs.writeFileSync(rogueFile,
    'fn leak(builder: wreq::ClientBuilder) -> wreq::ClientBuilder {\n'
    + '\twreq::ClientBuilder::cookie_store(builder, true)\n'
    + '}\n');
  const ufcsCookie = run(binary, ['policy'], fixture);
  assert.notEqual(
    ufcsCookie.status,
    0,
    `Expected UFCS wreq::ClientBuilder::cookie_store to be rejected:\n${ufcsCookie.output}`
  );
  assert.match(ufcsCookie.output, /cookie/i);

  fs.rmSync(path.join(fixture, 'crates/rogue'), { recursive: true });

  fs.writeFileSync(path.join(fixture, 'crates/platform/src/login_linux.rs'),
    'fn open_linux_login() {\n'
    + '\tlet _session = webkit6::NetworkSession::default();\n'
    + '}\n');
  const nonEphemeralLinux = run(binary, ['policy'], fixture);
  assert.notEqual(
    nonEphemeralLinux.status,
    0,
    `Expected login_linux.rs missing NetworkSession::new_ephemeral() to be rejected:\n${nonEphemeralLinux.output}`
  );
  assert.match(nonEphemeralLinux.output, /ephemeral|NetworkSession|linux/i);
  console.log('xtask policy rejects cookie_store bypasses, non-ephemeral Linux login, and extra args: passed');
});
