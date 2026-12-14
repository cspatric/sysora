'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const { lookup } = require('../sysora/lib/platform');

const SOURCE = path.join(__dirname, '..', 'sysora');

function makeTempDir() {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'sysora-npm-test-'));
}

function removeDir(directory) {
  fs.rmSync(directory, { recursive: true, force: true });
}

function hostEntry() {
  return lookup(process.platform, process.arch);
}

function writePlatformPackage(root, entry, version, script) {
  const directory = path.join(root, 'node_modules', ...entry.packageName.split('/'));
  fs.mkdirSync(path.join(directory, 'bin'), { recursive: true });
  fs.writeFileSync(
    path.join(directory, 'package.json'),
    JSON.stringify({ name: entry.packageName, version }),
  );
  const binary = path.join(directory, 'bin', 'sysora');
  fs.writeFileSync(binary, script, { mode: 0o755 });
  return binary;
}

function installLauncher(root, version) {
  const directory = path.join(root, 'node_modules', 'sysora');
  fs.mkdirSync(path.dirname(directory), { recursive: true });
  const copy = spawnSync('cp', ['-R', SOURCE, directory]);
  assert.equal(copy.status, 0);
  const manifestPath = path.join(directory, 'package.json');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  manifest.version = version;
  fs.writeFileSync(manifestPath, JSON.stringify(manifest));
  return path.join(directory, 'bin', 'sysora.js');
}

module.exports = {
  hostEntry,
  installLauncher,
  makeTempDir,
  removeDir,
  writePlatformPackage,
};
