'use strict';

const { spawn } = require('node:child_process');
const fs = require('node:fs');
const { constants } = require('node:os');
const path = require('node:path');

const { ResolveError, resolveBinary } = require('./resolve');

const FORWARDED_SIGNALS = Object.freeze([
  'SIGHUP',
  'SIGINT',
  'SIGQUIT',
  'SIGTERM',
  'SIGUSR1',
  'SIGUSR2',
  'SIGALRM',
]);
const NOT_RERAISED_SIGNALS = Object.freeze(['SIGUSR1']);
const EXIT_FAILURE = 1;
const EXIT_NOT_EXECUTABLE = 126;
const EXIT_NOT_FOUND = 127;
const SIGNAL_EXIT_BASE = 128;

function ownVersion() {
  const manifestPath = path.join(__dirname, '..', 'package.json');
  return JSON.parse(fs.readFileSync(manifestPath, 'utf8')).version;
}

function exitCodeForSignal(signal) {
  return SIGNAL_EXIT_BASE + (constants.signals[signal] ?? 0);
}

function shouldReraise(signal) {
  return !NOT_RERAISED_SIGNALS.includes(signal);
}

function supervise({ source, stderr, start }) {
  let child = null;
  const handlers = FORWARDED_SIGNALS.map((signal) => {
    const handler = () => {
      if (child !== null) {
        child.kill(signal);
      }
    };
    source.on(signal, handler);
    return [signal, handler];
  });
  const detach = () => {
    for (const [signal, handler] of handlers) {
      source.removeListener(signal, handler);
    }
  };
  return new Promise((resolve, reject) => {
    try {
      child = start();
    } catch (error) {
      detach();
      reject(error);
      return;
    }
    child.on('error', (error) => {
      if (error.syscall === 'kill') {
        stderr.write(`sysora: could not forward a signal to the binary: ${error.message}\n`);
        return;
      }
      detach();
      resolve({ error });
    });
    child.once('exit', (code, signal) => {
      detach();
      resolve({ code, signal });
    });
  });
}

function describeSpawnFailure(error, binary) {
  if (error.code === 'ENOENT') {
    return { message: `the binary ${binary} does not exist; reinstall sysora`, code: EXIT_NOT_FOUND };
  }
  if (error.code === 'EACCES') {
    return {
      message: `the binary ${binary} could not be executed (permission denied); check that it is executable, that its file system is not mounted noexec and that no SELinux or AppArmor policy blocks it, then reinstall sysora if the mode is wrong`,
      code: EXIT_NOT_EXECUTABLE,
    };
  }
  return { message: `could not start ${binary}: ${error.message}`, code: EXIT_FAILURE };
}

async function main(
  args,
  {
    spawnProcess = spawn,
    source = process,
    stderr = process.stderr,
    resolve = resolveBinary,
  } = {},
) {
  let binary;
  try {
    binary = resolve({ expectedVersion: ownVersion() });
  } catch (error) {
    if (error instanceof ResolveError) {
      stderr.write(`sysora: ${error.message}\n`);
      return { code: EXIT_FAILURE, signal: null };
    }
    throw error;
  }
  const outcome = await supervise({
    source,
    stderr,
    start: () => spawnProcess(binary, args, { stdio: 'inherit', shell: false, windowsHide: true }),
  });
  if (outcome.error) {
    const failure = describeSpawnFailure(outcome.error, binary);
    stderr.write(`sysora: ${failure.message}\n`);
    return { code: failure.code, signal: null };
  }
  return outcome;
}

module.exports = { FORWARDED_SIGNALS, exitCodeForSignal, main, shouldReraise };
