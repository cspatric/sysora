'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const { PLATFORMS, lookup } = require('../sysora/lib/platform');
const { TARGETS } = require('../scripts/build');

const SOURCE = path.join(__dirname, '..', 'sysora');
const manifest = JSON.parse(fs.readFileSync(path.join(SOURCE, 'package.json'), 'utf8'));

test('every platform names a scoped package for its own os and cpu', () => {
  for (const [key, entry] of Object.entries(PLATFORMS)) {
    assert.equal(key, `${entry.os}-${entry.cpu}`);
    assert.equal(entry.packageName, `@sysora/cli-${key}`);
  }
});

test('every platform has a release target and every target has a platform', () => {
  assert.deepEqual(Object.keys(TARGETS).sort(), Object.keys(PLATFORMS).sort());
});

test('unknown platforms are not supported', () => {
  assert.equal(lookup('darwin', 'arm64'), null);
  assert.equal(lookup('win32', 'x64'), null);
  assert.equal(lookup('linux', 'riscv64'), null);
  assert.equal(lookup('__proto__', ''), null);
  assert.equal(lookup('constructor', ''), null);
});

test('the manifest declares exactly the platform packages as optional dependencies', () => {
  const declared = Object.keys(manifest.optionalDependencies).sort();
  const expected = Object.values(PLATFORMS)
    .map((entry) => entry.packageName)
    .sort();
  assert.deepEqual(declared, expected);
});

test('the manifest is restricted to linux and runs nothing at install time', () => {
  assert.deepEqual(manifest.os, ['linux']);
  assert.equal(manifest.bin.sysora, 'bin/sysora.js');
  assert.equal(manifest.scripts, undefined);
  assert.equal(manifest.dependencies, undefined);
  for (const entry of manifest.files.filter((name) => name !== 'LICENSE')) {
    assert.ok(fs.existsSync(path.join(SOURCE, entry)), entry);
  }
});

test('the source tree cannot be published by mistake', () => {
  assert.equal(manifest.private, true);
});
