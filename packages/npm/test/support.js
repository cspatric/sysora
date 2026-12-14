'use strict';

const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const { lookup } = require('../sysora/lib/platform');
const { TARGETS } = require('../scripts/build');

const SOURCE = path.join(__dirname, '..', 'sysora');
const ELF_MACHINE_OFFSET = 18;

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

function fakeBinary(machine, { elfClass = 2, data = 1 } = {}) {
  const bytes = Buffer.alloc(64);
  Buffer.from([0x7f, 0x45, 0x4c, 0x46, elfClass, data, 1]).copy(bytes);
  bytes.writeUInt16LE(machine, ELF_MACHINE_OFFSET);
  return bytes;
}

function makeArtifacts(directory, version, { contents = {}, skip = [] } = {}) {
  fs.mkdirSync(directory, { recursive: true });
  for (const [key, target] of Object.entries(TARGETS)) {
    if (skip.includes(key)) {
      continue;
    }
    const name = `sysora-v${version}-${target.rustTarget}`;
    const staging = fs.mkdtempSync(path.join(directory, '.pack-'));
    const inner = path.join(staging, name);
    fs.mkdirSync(inner);
    const content = contents[key] ?? fakeBinary(target.elfMachine);
    if (content.symlinkTo !== undefined) {
      fs.symlinkSync(content.symlinkTo, path.join(inner, 'sysora'));
    } else {
      fs.writeFileSync(path.join(inner, 'sysora'), content, { mode: 0o755 });
    }
    fs.writeFileSync(path.join(inner, 'LICENSE'), 'license\n');
    const tarball = path.join(directory, `${name}.tar.gz`);
    const packed = spawnSync('tar', ['-czf', tarball, '-C', staging, name]);
    assert.equal(packed.status, 0);
    removeDir(staging);
    const digest = crypto.createHash('sha256').update(fs.readFileSync(tarball)).digest('hex');
    fs.writeFileSync(`${tarball}.sha256`, `${digest}  ${name}.tar.gz\n`);
  }
}

module.exports = {
  fakeBinary,
  hostEntry,
  installLauncher,
  makeArtifacts,
  makeTempDir,
  removeDir,
  writePlatformPackage,
};
