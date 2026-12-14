'use strict';

const { spawn } = require('node:child_process');
const fs = require('node:fs');
const { constants } = require('node:os');
const path = require('node:path');

const { ResolveError, resolveBinary } = require('./resolve');

const FORWARDED_SIGNALS = Object.freeze(['SIGINT', 'SIGTERM', 'SIGHUP', 'SIGQUIT']);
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

function supervise(child, source) {
  const handlers = FORWARDED_SIGNALS.map((signal) => {
    const handler = () => {
      child.kill(signal);
    };
    source.on(signal, handler);
    return [signal, handler];
  });
  const detach = () => {
    for (const [signal, handler] of handlers) {
      source.removeListener(signal, handler);
    }
  };
  return new Promise((resolve) => {
    child.once('error', (error) => {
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
      message: `the binary ${binary} is not executable; reinstall sysora`,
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
  const child = spawnProcess(binary, args, { stdio: 'inherit', shell: false, windowsHide: true });
  const outcome = await supervise(child, source);
  if (outcome.error) {
    const failure = describeSpawnFailure(outcome.error, binary);
    stderr.write(`sysora: ${failure.message}\n`);
    return { code: failure.code, signal: null };
  }
  return outcome;
}

module.exports = { exitCodeForSignal, main };
