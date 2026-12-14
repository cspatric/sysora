'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const { ResolveError, resolveBinary } = require('../sysora/lib/resolve');
const { makeTempDir, removeDir } = require('./support');

function writeManifest(root, version) {
  const manifestPath = path.join(root, 'package.json');
  fs.writeFileSync(manifestPath, JSON.stringify({ name: 'platform', version }));
  return manifestPath;
}

function notFound() {
  const error = new Error('Cannot find module');
  error.code = 'MODULE_NOT_FOUND';
  throw error;
}

function temporaryRoot(t) {
  const root = makeTempDir();
  t.after(() => removeDir(root));
  return root;
}

test('an unsupported platform lists the supported ones', () => {
  assert.throws(
    () => resolveBinary({ platform: 'darwin', arch: 'arm64' }),
    (error) =>
      error instanceof ResolveError &&
      error.message.includes('darwin-arm64') &&
      error.message.includes('linux-x64') &&
      error.message.includes('linux-arm64'),
  );
});

test('a missing platform package asks for optional dependencies', () => {
  assert.throws(
    () => resolveBinary({ platform: 'linux', arch: 'x64', resolve: notFound }),
    (error) =>
      error instanceof ResolveError &&
      error.message.includes('@sysora/cli-linux-x64') &&
      error.message.includes('--omit=optional'),
  );
});

test('other resolution failures are not hidden', () => {
  const failure = new Error('permission denied');
  failure.code = 'EACCES';
  assert.throws(
    () =>
      resolveBinary({
        platform: 'linux',
        arch: 'x64',
        resolve: () => {
          throw failure;
        },
      }),
    (error) => error === failure,
  );
});

test('the binary is resolved next to the platform manifest', (t) => {
  const root = temporaryRoot(t);
  const manifestPath = writeManifest(root, '1.2.3');
  const requests = [];
  const binary = resolveBinary({
    platform: 'linux',
    arch: 'arm64',
    expectedVersion: '1.2.3',
    resolve: (request) => {
      requests.push(request);
      return manifestPath;
    },
  });
  assert.deepEqual(requests, ['@sysora/cli-linux-arm64/package.json']);
  assert.equal(binary, path.join(root, 'bin', 'sysora'));
});

test('a platform package of another version is rejected', (t) => {
  const root = temporaryRoot(t);
  const manifestPath = writeManifest(root, '2.0.0');
  assert.throws(
    () =>
      resolveBinary({
        platform: 'linux',
        arch: 'x64',
        expectedVersion: '1.0.0',
        resolve: () => manifestPath,
      }),
    (error) =>
      error instanceof ResolveError &&
      error.message.includes('2.0.0') &&
      error.message.includes('1.0.0'),
  );
});

test('an unreadable manifest counts as an unknown version', (t) => {
  const root = temporaryRoot(t);
  const manifestPath = path.join(root, 'package.json');
  fs.writeFileSync(manifestPath, '{not json');
  assert.throws(
    () =>
      resolveBinary({
        platform: 'linux',
        arch: 'x64',
        expectedVersion: '1.0.0',
        resolve: () => manifestPath,
      }),
    (error) => error instanceof ResolveError && error.message.includes('unknown'),
  );
});

test('the version is not compared when none is expected', (t) => {
  const root = temporaryRoot(t);
  const manifestPath = writeManifest(root, '2.0.0');
  const binary = resolveBinary({ platform: 'linux', arch: 'x64', resolve: () => manifestPath });
  assert.equal(binary, path.join(root, 'bin', 'sysora'));
});
