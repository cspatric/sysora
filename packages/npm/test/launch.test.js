'use strict';

const assert = require('node:assert/strict');
const { spawn, spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const { exitCodeForSignal } = require('../sysora/lib/launch');
const {
  hostEntry,
  installLauncher,
  makeTempDir,
  removeDir,
  writePlatformPackage,
} = require('./support');

const VERSION = '1.2.3';
const SIGNAL_TIMEOUT_MS = 20000;
const skip = hostEntry() === null ? 'sysora has no binary for this platform' : false;

function installation(t, script, { binaryVersion = VERSION } = {}) {
  const root = makeTempDir();
  t.after(() => removeDir(root));
  const binary = writePlatformPackage(root, hostEntry(), binaryVersion, script);
  const launcher = installLauncher(root, VERSION);
  return { root, binary, launcher };
}

function run(launcher, args = []) {
  return spawnSync(process.execPath, [launcher, ...args], { encoding: 'utf8' });
}

test('exit codes for signals follow the shell convention', () => {
  assert.equal(exitCodeForSignal('SIGINT'), 130);
  assert.equal(exitCodeForSignal('SIGTERM'), 143);
  assert.equal(exitCodeForSignal('SIGNOTREAL'), 128);
});

test('arguments reach the binary untouched and without a shell', { skip }, (t) => {
  const script = '#!/bin/sh\nfor argument in "$@"; do printf "[%s]\\n" "$argument"; done\n';
  const { launcher } = installation(t, script);
  const result = run(launcher, ['a b', '$HOME', ';echo hi', "it's", '*', '']);
  assert.equal(result.status, 0);
  assert.equal(result.stdout, "[a b]\n[$HOME]\n[;echo hi]\n[it's]\n[*]\n[]\n");
});

test('the exit status of the binary is the exit status of the launcher', { skip }, (t) => {
  const { launcher } = installation(t, '#!/bin/sh\nexit 7\n');
  assert.equal(run(launcher).status, 7);
});

test('a binary killed by a signal takes the launcher down with the same signal', { skip }, (t) => {
  const { launcher } = installation(t, '#!/bin/sh\nkill -TERM $$\n');
  const result = run(launcher);
  assert.equal(result.signal, 'SIGTERM');
  assert.equal(result.status, null);
});

test(
  'a termination signal sent to the launcher reaches the binary',
  { skip, timeout: SIGNAL_TIMEOUT_MS },
  async (t) => {
    const script =
      "#!/bin/sh\ntrap 'echo terminated; exit 42' TERM\necho ready\nwhile :; do sleep 0.05; done\n";
    const { launcher } = installation(t, script);
    const child = spawn(process.execPath, [launcher], { stdio: ['ignore', 'pipe', 'inherit'] });
    let output = '';
    const ready = new Promise((resolve) => {
      child.stdout.on('data', (chunk) => {
        output += chunk;
        if (output.includes('ready')) {
          resolve();
        }
      });
    });
    const closed = new Promise((resolve) => {
      child.once('close', (code, signal) => resolve({ code, signal }));
    });
    await ready;
    child.kill('SIGTERM');
    assert.deepEqual(await closed, { code: 42, signal: null });
    assert.ok(output.includes('terminated'));
  },
);

test('a missing platform package stops the launcher with advice', { skip }, (t) => {
  const { root, launcher } = installation(t, '#!/bin/sh\nexit 0\n');
  removeDir(path.join(root, 'node_modules', '@sysora'));
  const result = run(launcher);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /not installed[^]*--omit=optional/);
});

test('a platform package of another version stops the launcher', { skip }, (t) => {
  const { launcher } = installation(t, '#!/bin/sh\nexit 0\n', { binaryVersion: '9.9.9' });
  const result = run(launcher);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /9\.9\.9[^]*1\.2\.3/);
});

test('a binary that is not executable is reported with status 126', { skip }, (t) => {
  const { binary, launcher } = installation(t, '#!/bin/sh\nexit 0\n');
  fs.chmodSync(binary, 0o644);
  const result = run(launcher);
  assert.equal(result.status, 126);
  assert.match(result.stderr, /not executable/);
});

test('a binary that is missing is reported with status 127', { skip }, (t) => {
  const { binary, launcher } = installation(t, '#!/bin/sh\nexit 0\n');
  fs.rmSync(binary);
  const result = run(launcher);
  assert.equal(result.status, 127);
  assert.match(result.stderr, /does not exist/);
});
