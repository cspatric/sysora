'use strict';

const assert = require('node:assert/strict');
const { spawn, spawnSync } = require('node:child_process');
const { EventEmitter } = require('node:events');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const {
  FORWARDED_SIGNALS,
  exitCodeForSignal,
  main,
  shouldReraise,
} = require('../sysora/lib/launch');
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

class FakeChild extends EventEmitter {
  constructor() {
    super();
    this.signals = [];
  }

  kill(signal) {
    this.signals.push(signal);
    return true;
  }
}

function recordingSource(events) {
  const source = new EventEmitter();
  const listen = source.on.bind(source);
  source.on = (signal, handler) => {
    events.push(`listen ${signal}`);
    return listen(signal, handler);
  };
  return source;
}

function fakeLaunch({ spawnProcess, source = new EventEmitter() }) {
  const written = [];
  const stderr = { write: (text) => written.push(text) };
  const running = main(['--flag'], {
    spawnProcess,
    source,
    stderr,
    resolve: () => '/fake/bin/sysora',
  });
  return { running, written, source };
}

function tick() {
  return new Promise((resolve) => {
    setImmediate(resolve);
  });
}

function terminateGroup(child) {
  try {
    process.kill(-child.pid, 'SIGKILL');
  } catch {
    child.kill('SIGKILL');
  }
}

test('exit codes for signals follow the shell convention', () => {
  assert.equal(exitCodeForSignal('SIGINT'), 130);
  assert.equal(exitCodeForSignal('SIGTERM'), 143);
  assert.equal(exitCodeForSignal('SIGNOTREAL'), 128);
});

test('only a signal that would terminate the launcher is raised again', () => {
  assert.ok(shouldReraise('SIGTERM'));
  assert.ok(shouldReraise('SIGINT'));
  assert.ok(!shouldReraise('SIGUSR1'));
});

test('every handler is installed before the binary starts', async () => {
  const events = [];
  const child = new FakeChild();
  const { running } = fakeLaunch({
    source: recordingSource(events),
    spawnProcess: () => {
      events.push('spawn');
      return child;
    },
  });
  child.emit('exit', 0, null);
  await running;
  assert.equal(events.indexOf('spawn'), FORWARDED_SIGNALS.length);
  assert.deepEqual(
    events.slice(0, FORWARDED_SIGNALS.length),
    FORWARDED_SIGNALS.map((signal) => `listen ${signal}`),
  );
});

test('each forwarded signal reaches the binary and the handlers go away with it', async () => {
  const child = new FakeChild();
  const { running, source } = fakeLaunch({ spawnProcess: () => child });
  for (const signal of FORWARDED_SIGNALS) {
    source.emit(signal);
  }
  assert.deepEqual(child.signals, [...FORWARDED_SIGNALS]);
  child.emit('exit', 0, null);
  assert.deepEqual(await running, { code: 0, signal: null });
  for (const signal of FORWARDED_SIGNALS) {
    assert.equal(source.listenerCount(signal), 0, signal);
  }
});

test('a failed attempt to forward a signal is not a failure to start', async () => {
  const child = new FakeChild();
  const { running, written } = fakeLaunch({ spawnProcess: () => child });
  let settled = false;
  running.then(() => {
    settled = true;
  });
  child.emit('error', Object.assign(new Error('kill EPERM'), { code: 'EPERM', syscall: 'kill' }));
  await tick();
  assert.equal(settled, false);
  assert.match(written.join(''), /could not forward a signal[^]*kill EPERM/);
  child.emit('exit', 3, null);
  assert.deepEqual(await running, { code: 3, signal: null });
});

test('a start that fails is reported with the shell convention for the status', async () => {
  const cases = [
    { code: 'ENOENT', status: 127, text: /does not exist/ },
    { code: 'EACCES', status: 126, text: /permission denied[^]*noexec[^]*SELinux/ },
    { code: 'EAGAIN', status: 1, text: /could not start \/fake\/bin\/sysora: boom/ },
  ];
  for (const { code, status, text } of cases) {
    const child = new FakeChild();
    const { running, written, source } = fakeLaunch({ spawnProcess: () => child });
    child.emit('error', Object.assign(new Error('boom'), { code, syscall: 'spawn /fake/bin/sysora' }));
    assert.deepEqual(await running, { code: status, signal: null }, code);
    assert.match(written.join(''), text, code);
    assert.equal(source.listenerCount('SIGTERM'), 0);
  }
});

test('a spawn that throws removes the handlers and rejects', async () => {
  const source = new EventEmitter();
  const { running } = fakeLaunch({
    source,
    spawnProcess: () => {
      throw new Error('cannot spawn');
    },
  });
  await assert.rejects(running, /cannot spawn/);
  for (const signal of FORWARDED_SIGNALS) {
    assert.equal(source.listenerCount(signal), 0, signal);
  }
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

for (const { signal, trap } of [
  { signal: 'SIGTERM', trap: 'TERM' },
  { signal: 'SIGHUP', trap: 'HUP' },
  { signal: 'SIGUSR1', trap: 'USR1' },
  { signal: 'SIGUSR2', trap: 'USR2' },
]) {
  test(
    `${signal} sent to the launcher reaches the binary`,
    { skip, timeout: SIGNAL_TIMEOUT_MS },
    async (t) => {
      const script = `#!/bin/sh\ntrap 'echo received; exit 42' ${trap}\necho ready\nwhile :; do sleep 0.05; done\n`;
      const { launcher } = installation(t, script);
      const child = spawn(process.execPath, [launcher], {
        stdio: ['ignore', 'pipe', 'inherit'],
        detached: true,
      });
      t.after(() => terminateGroup(child));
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
        child.once('close', (code, closedBy) => resolve({ code, signal: closedBy }));
      });
      await ready;
      child.kill(signal);
      assert.deepEqual(await closed, { code: 42, signal: null });
      assert.ok(output.includes('received'));
    },
  );
}

test('the launcher forwards the signals that end a process by default', () => {
  assert.deepEqual(
    [...FORWARDED_SIGNALS],
    ['SIGHUP', 'SIGINT', 'SIGQUIT', 'SIGTERM', 'SIGUSR1', 'SIGUSR2', 'SIGALRM'],
  );
});

test('a user signal that kills the binary does not start the inspector', { skip }, (t) => {
  const { launcher } = installation(t, '#!/bin/sh\nkill -USR1 $$\n');
  const result = run(launcher);
  assert.equal(result.status, 138);
  assert.doesNotMatch(result.stderr, /Debugger listening/);
});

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
  assert.match(result.stderr, /permission denied[^]*noexec/);
});

test('a binary that is missing is reported with status 127', { skip }, (t) => {
  const { binary, launcher } = installation(t, '#!/bin/sh\nexit 0\n');
  fs.rmSync(binary);
  const result = run(launcher);
  assert.equal(result.status, 127);
  assert.match(result.stderr, /does not exist/);
});
