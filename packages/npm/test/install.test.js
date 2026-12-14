'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const test = require('node:test');

const { build } = require('../scripts/build');
const { hostEntry, makeArtifacts, makeTempDir, removeDir } = require('./support');

const VERSION = '0.1.0-alpha.1';
const INSTALL_TIMEOUT_MS = 180000;

function npmAvailable() {
  const result = spawnSync('npm', ['--version'], { encoding: 'utf8' });
  return result.status === 0;
}

function skipReason() {
  if (hostEntry() === null) {
    return 'sysora has no binary for this platform';
  }
  return npmAvailable() ? false : 'npm is not available';
}

function npm(args, environment) {
  const result = spawnSync('npm', args, { encoding: 'utf8', env: environment });
  assert.equal(result.status, 0, `npm ${args.join(' ')}\n${result.stderr}`);
  return result.stdout.trim();
}

test(
  'the staged packages install from tarballs and the installed command runs the binary',
  { timeout: INSTALL_TIMEOUT_MS },
  (t) => {
    const reason = skipReason();
    if (reason) {
      t.skip(reason);
      return;
    }
    const root = makeTempDir();
    t.after(() => removeDir(root));
    const artifacts = path.join(root, 'dist');
    const out = path.join(root, 'out');
    const packs = path.join(root, 'packs');
    const prefix = path.join(root, 'prefix');
    fs.mkdirSync(packs);
    fs.mkdirSync(prefix);
    makeArtifacts(artifacts, VERSION);
    const manifest = build({ version: VERSION, artifacts, out });
    const host = hostEntry();
    const hostPackage = manifest.packages.find((entry) => entry.name === host.packageName);
    const staged = path.join(out, hostPackage.directory, 'bin', 'sysora');
    fs.writeFileSync(staged, '#!/bin/sh\necho "native $*"\n');
    fs.chmodSync(staged, 0o755);
    const environment = {
      ...process.env,
      npm_config_cache: path.join(root, 'cache'),
      npm_config_userconfig: path.join(root, 'npmrc'),
      npm_config_globalconfig: path.join(root, 'npmrc-global'),
      npm_config_update_notifier: 'false',
      npm_config_audit: 'false',
      npm_config_fund: 'false',
    };
    const tarballs = new Map();
    for (const entry of manifest.packages) {
      const file = npm(
        ['pack', path.join(out, entry.directory), '--pack-destination', packs],
        environment,
      );
      tarballs.set(entry.name, path.join(packs, file.split('\n').pop()));
    }
    npm(
      [
        'install',
        '--prefix',
        prefix,
        '--offline',
        '--no-audit',
        '--no-fund',
        tarballs.get('sysora'),
        tarballs.get(host.packageName),
      ],
      environment,
    );
    const installed = path.join(prefix, 'node_modules', host.packageName, 'bin', 'sysora');
    assert.notEqual(fs.statSync(installed).mode & 0o111, 0, 'the binary lost its executable bit');
    const command = path.join(prefix, 'node_modules', '.bin', 'sysora');
    const result = spawnSync(command, ['one', 'two words'], { encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, 'native one two words\n');
  },
);
