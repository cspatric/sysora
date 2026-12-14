#!/usr/bin/env node
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const { distTag, isValidVersion } = require('./lib/version');

const USAGE =
  'usage: publish.js --manifest <file> [--dry-run] [--no-provenance] [--wait <seconds>]';
const DEFAULT_WAIT_SECONDS = 1800;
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

function readManifest(file) {
  const manifest = JSON.parse(fs.readFileSync(file, 'utf8'));
  if (!isValidVersion(manifest.version) || !Array.isArray(manifest.packages)) {
    throw new PublishError(`${file} is not a package manifest written by build.js`);
  }
  for (const entry of manifest.packages) {
    if (entry.version !== manifest.version || typeof entry.name !== 'string') {
      throw new PublishError(
        `${file} lists ${JSON.stringify(entry)}, which does not match ${manifest.version}`,
      );
    }
    if (typeof entry.directory !== 'string') {
      throw new PublishError(`${file} lists ${entry.name} without a directory`);
    }
  }
  return manifest;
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
  const result = run('npm', ['view', `${name}@${version}`, 'version'], { encoding: 'utf8' });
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

async function waitUntilAvailable(entry, { run, sleep, waitSeconds }) {
  const limit = waitSeconds * MILLISECONDS_PER_SECOND;
  for (let waited = 0; ; waited += POLL_INTERVAL_MS) {
    if (alreadyPublished(entry, run)) {
      return;
    }
    if (waited >= limit) {
      throw new PublishError(
        `${entry.name}@${entry.version} was published but the registry does not serve it after ${waitSeconds} seconds`,
      );
    }
    await sleep(POLL_INTERVAL_MS);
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

async function publish(
  options,
  {
    run = spawnSync,
    log = defaultLog,
    sleep = defaultSleep,
    environment = process.env,
  } = {},
) {
  if (options.provenance && environment.GITHUB_ACTIONS !== 'true') {
    throw new PublishError(
      'provenance statements can only be generated in GitHub Actions; pass --no-provenance to publish from a terminal',
    );
  }
  const manifest = readManifest(options.manifest);
  const tag = distTag(manifest.version);
  const base = path.dirname(path.resolve(options.manifest));
  for (const entry of manifest.packages) {
    if (!options.dryRun && alreadyPublished(entry, run)) {
      log(`${entry.name}@${entry.version} is already published, skipping`);
      continue;
    }
    const args = publishArguments({
      directory: path.resolve(base, entry.directory),
      tag,
      provenance: options.provenance,
      dryRun: options.dryRun,
    });
    log(`npm ${args.join(' ')}`);
    const result = run('npm', args, { stdio: 'inherit' });
    if (result.error || result.status !== 0) {
      throw new PublishError(`publishing ${entry.name}@${entry.version} failed`);
    }
    if (options.dryRun) {
      continue;
    }
    if (options.waitSeconds === 0) {
      log(`${entry.name}@${entry.version} is published`);
      continue;
    }
    await waitUntilAvailable(entry, { run, sleep, waitSeconds: options.waitSeconds });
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
  waitUntilAvailable,
};
