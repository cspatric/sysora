#!/usr/bin/env node
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { performance } = require('node:perf_hooks');
const { spawnSync } = require('node:child_process');

const { PLATFORMS } = require('../sysora/lib/platform');
const { sha256Of } = require('./lib/digest');
const { distTag, isValidVersion } = require('./lib/version');

const USAGE =
  'usage: publish.js --manifest <file> [--dry-run] [--no-provenance] [--wait <seconds>]';
const MAIN_NAME = 'sysora';
const BINARY_PATH = path.join('bin', 'sysora');
const DEFAULT_WAIT_SECONDS = 900;
const POLL_INTERVAL_MS = 10000;
const MILLISECONDS_PER_SECOND = 1000;

class PublishError extends Error {
  constructor(message) {
    super(message);
    this.name = 'PublishError';
  }
}

function parseArguments(argv) {
  const options = {
    manifest: null,
    dryRun: false,
    provenance: true,
    waitSeconds: DEFAULT_WAIT_SECONDS,
  };
  let waitGiven = false;
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    const value = argv[index + 1];
    if (flag === '--manifest' && value !== undefined && options.manifest === null) {
      options.manifest = value;
      index += 1;
    } else if (flag === '--wait' && /^\d+$/.test(value ?? '') && !waitGiven) {
      options.waitSeconds = Number(value);
      waitGiven = true;
      index += 1;
    } else if (flag === '--dry-run') {
      options.dryRun = true;
    } else if (flag === '--no-provenance') {
      options.provenance = false;
    } else {
      throw new PublishError(USAGE);
    }
  }
  if (options.manifest === null) {
    throw new PublishError(USAGE);
  }
  return options;
}

function projectNames() {
  return new Set([MAIN_NAME, ...Object.values(PLATFORMS).map((entry) => entry.packageName)]);
}

function readJson(file) {
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch (error) {
    throw new PublishError(`cannot read ${file}: ${error.message}`);
  }
}

function readManifest(file) {
  const manifest = readJson(file);
  if (
    !isValidVersion(manifest.version) ||
    !Array.isArray(manifest.packages) ||
    manifest.packages.length === 0
  ) {
    throw new PublishError(`${file} is not a package manifest written by build.js`);
  }
  const expected = projectNames();
  const seen = new Set();
  for (const entry of manifest.packages) {
    if (typeof entry.name !== 'string' || !expected.has(entry.name) || seen.has(entry.name)) {
      throw new PublishError(
        `${file} lists ${JSON.stringify(entry.name)}, which is not a package of this project or is listed twice`,
      );
    }
    seen.add(entry.name);
    if (entry.version !== manifest.version) {
      throw new PublishError(
        `${file} lists ${JSON.stringify(entry)}, which does not match ${manifest.version}`,
      );
    }
    if (typeof entry.directory !== 'string') {
      throw new PublishError(`${file} lists ${entry.name} without a directory`);
    }
  }
  for (const name of expected) {
    if (!seen.has(name)) {
      throw new PublishError(`${file} does not list ${name}`);
    }
  }
  if (manifest.packages.at(-1).name !== MAIN_NAME) {
    throw new PublishError(
      `${file} must list ${MAIN_NAME} after the platform packages that it depends on`,
    );
  }
  return manifest;
}

function stagedDirectory(base, entry) {
  let real;
  try {
    real = fs.realpathSync(path.resolve(base, entry.directory));
  } catch {
    throw new PublishError(`${entry.name} is not staged at ${entry.directory}`);
  }
  const relative = path.relative(base, real);
  if (
    relative === '' ||
    relative === '..' ||
    relative.startsWith(`..${path.sep}`) ||
    path.isAbsolute(relative)
  ) {
    throw new PublishError(
      `${entry.name} is staged at ${entry.directory}, which is not inside the directory of the manifest`,
    );
  }
  return real;
}

function verifyBinary(entry, directory) {
  if (typeof entry.binarySha256 !== 'string') {
    throw new PublishError(`the manifest records no digest for the binary of ${entry.name}`);
  }
  const binary = path.join(directory, BINARY_PATH);
  let stats;
  try {
    stats = fs.lstatSync(binary);
  } catch {
    throw new PublishError(`${entry.name} has no binary at ${binary}`);
  }
  if (!stats.isFile()) {
    throw new PublishError(`the binary of ${entry.name} is not a regular file`);
  }
  if (sha256Of(binary) !== entry.binarySha256) {
    throw new PublishError(
      `the binary of ${entry.name} is not the one that was staged: its digest differs from the manifest`,
    );
  }
}

function verifyModels(entry, directory) {
  if (entry.models === undefined) {
    return;
  }
  if (!Array.isArray(entry.models) || entry.models.length === 0) {
    throw new PublishError(`the manifest lists no model file for ${entry.name}`);
  }
  for (const model of entry.models) {
    const file = path.resolve(directory, String(model.path));
    const relative = path.relative(directory, file);
    if (relative.startsWith('..') || path.isAbsolute(relative)) {
      throw new PublishError(`a model file of ${entry.name} is outside its package: ${model.path}`);
    }
    const stats = fs.lstatSync(file, { throwIfNoEntry: false });
    if (stats === undefined || !stats.isFile()) {
      throw new PublishError(`${entry.name} has no regular model file at ${model.path}`);
    }
    if (sha256Of(file) !== model.sha256) {
      throw new PublishError(
        `the model file ${model.path} of ${entry.name} is not the one that was staged`,
      );
    }
  }
}

function verifyStaged(manifest, base) {
  return manifest.packages.map((entry) => {
    const directory = stagedDirectory(base, entry);
    const staged = readJson(path.join(directory, 'package.json'));
    if (staged.name !== entry.name || staged.version !== entry.version) {
      throw new PublishError(
        `${directory} holds ${staged.name}@${staged.version}, but the manifest lists ${entry.name}@${entry.version}`,
      );
    }
    if (entry.name !== MAIN_NAME) {
      verifyBinary(entry, directory);
      verifyModels(entry, directory);
    }
    return { entry, directory };
  });
}

function publishArguments({ directory, tag, provenance, dryRun }) {
  const args = ['publish', directory, '--access', 'public', '--tag', tag];
  if (provenance) {
    args.push('--provenance');
  }
  if (dryRun) {
    args.push('--dry-run');
  }
  return args;
}

function alreadyPublished({ name, version }, run = spawnSync) {
  const result = run('npm', ['view', '--prefer-online', `${name}@${version}`, 'version'], {
    encoding: 'utf8',
  });
  if (result.error) {
    throw new PublishError(`could not run npm: ${result.error.message}`);
  }
  if (result.status === 0) {
    return result.stdout.trim() === version;
  }
  if (/E404|404 Not Found/.test(result.stderr)) {
    return false;
  }
  throw new PublishError(
    `could not query the registry for ${name}@${version}: ${result.stderr.trim()}`,
  );
}

async function waitUntilAvailable(entry, { run, sleep, now, waitSeconds }) {
  const deadline = now() + waitSeconds * MILLISECONDS_PER_SECOND;
  let lastError = null;
  for (;;) {
    try {
      if (alreadyPublished(entry, run)) {
        return;
      }
      lastError = null;
    } catch (error) {
      if (!(error instanceof PublishError)) {
        throw error;
      }
      lastError = error;
    }
    const remaining = deadline - now();
    if (remaining <= 0) {
      const detail = lastError === null ? '' : `; the last query failed: ${lastError.message}`;
      throw new PublishError(
        `${entry.name}@${entry.version} was published but the registry does not serve it after ${waitSeconds} seconds${detail}`,
      );
    }
    await sleep(Math.min(POLL_INTERVAL_MS, remaining));
  }
}

function defaultSleep(milliseconds) {
  return new Promise((resolve) => {
    setTimeout(resolve, milliseconds);
  });
}

function defaultLog(line) {
  process.stdout.write(`${line}\n`);
}

function failureReason(result) {
  return result.error ? result.error.message : `npm exited with status ${result.status}`;
}

async function publish(
  options,
  {
    run = spawnSync,
    log = defaultLog,
    sleep = defaultSleep,
    now = () => performance.now(),
    environment = process.env,
  } = {},
) {
  if (options.provenance && environment.GITHUB_ACTIONS !== 'true') {
    throw new PublishError(
      'provenance statements can only be generated in GitHub Actions; pass --no-provenance to publish from a terminal',
    );
  }
  const manifest = readManifest(options.manifest);
  const base = fs.realpathSync(path.dirname(path.resolve(options.manifest)));
  const staged = verifyStaged(manifest, base);
  const tag = distTag(manifest.version);
  for (const { entry, directory } of staged) {
    if (!options.dryRun && alreadyPublished(entry, run)) {
      log(`${entry.name}@${entry.version} is already published, skipping`);
      continue;
    }
    const args = publishArguments({
      directory,
      tag,
      provenance: options.provenance,
      dryRun: options.dryRun,
    });
    log(`npm ${args.join(' ')}`);
    const result = run('npm', args, { stdio: 'inherit' });
    if (result.error || result.status !== 0) {
      throw new PublishError(
        `publishing ${entry.name}@${entry.version} failed: ${failureReason(result)}`,
      );
    }
    if (options.dryRun) {
      continue;
    }
    if (options.waitSeconds === 0) {
      log(`${entry.name}@${entry.version} is published`);
      continue;
    }
    await waitUntilAvailable(entry, { run, sleep, now, waitSeconds: options.waitSeconds });
    log(`${entry.name}@${entry.version} is available`);
  }
}

async function main(argv) {
  try {
    await publish(parseArguments(argv));
    return 0;
  } catch (error) {
    if (error instanceof PublishError) {
      process.stderr.write(`publish: ${error.message}\n`);
      return 1;
    }
    throw error;
  }
}

if (require.main === module) {
  main(process.argv.slice(2)).then((code) => {
    process.exitCode = code;
  });
}

module.exports = {
  PublishError,
  alreadyPublished,
  main,
  parseArguments,
  publish,
  publishArguments,
  readManifest,
  verifyStaged,
  waitUntilAvailable,
};
