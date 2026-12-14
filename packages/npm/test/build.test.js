'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const test = require('node:test');

const {
  BuildError,
  TARGETS,
  build,
  checkElf,
  parseArguments,
} = require('../scripts/build');
const { PLATFORMS } = require('../sysora/lib/platform');
const { fakeBinary, makeArtifacts, makeTempDir, removeDir } = require('./support');

const VERSION = '0.1.0-alpha.1';
const SCRIPT = path.join(__dirname, '..', 'scripts', 'build.js');

function workspace(t) {
  const root = makeTempDir();
  t.after(() => removeDir(root));
  return { root, artifacts: path.join(root, 'dist'), out: path.join(root, 'out') };
}

function readJson(...segments) {
  return JSON.parse(fs.readFileSync(path.join(...segments), 'utf8'));
}

function buildFails(options, pattern) {
  assert.throws(
    () => build(options),
    (error) => error instanceof BuildError && pattern.test(error.message),
  );
}

test('the platform packages are staged before the launcher package', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const manifest = build({ version: VERSION, artifacts, out });
  const expected = [...Object.values(PLATFORMS).map((entry) => entry.packageName), 'sysora'];
  assert.deepEqual(
    manifest.packages.map((entry) => entry.name),
    expected,
  );
  assert.deepEqual(readJson(out, 'npm-manifest.json'), manifest);
  assert.ok(manifest.packages.every((entry) => entry.version === VERSION));
});

test('a platform package holds only the binary and describes its platform', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  build({ version: VERSION, artifacts, out });
  for (const [key, entry] of Object.entries(PLATFORMS)) {
    const directory = path.join(out, 'packages', `cli-${key}`);
    const manifest = readJson(directory, 'package.json');
    assert.equal(manifest.name, entry.packageName);
    assert.equal(manifest.version, VERSION);
    assert.deepEqual(manifest.os, [entry.os]);
    assert.deepEqual(manifest.cpu, [entry.cpu]);
    assert.deepEqual(manifest.files, ['bin']);
    assert.equal(manifest.preferUnplugged, true);
    assert.deepEqual(manifest.publishConfig, { access: 'public' });
    assert.equal(manifest.license, 'Apache-2.0');
    assert.equal(manifest.repository.url, 'git+https://github.com/cspatric/sysora.git');
    assert.equal(manifest.repository.directory, undefined);
    assert.equal(manifest.scripts, undefined);
    assert.equal(manifest.dependencies, undefined);
    assert.equal(manifest.bin, undefined);
    const binary = path.join(directory, 'bin', 'sysora');
    assert.equal(fs.statSync(binary).mode & 0o777, 0o755);
    assert.deepEqual(fs.readFileSync(binary), fakeBinary(TARGETS[key].elfMachine));
    assert.ok(fs.existsSync(path.join(directory, 'LICENSE')));
    assert.ok(fs.existsSync(path.join(directory, 'README.md')));
  }
});

test('the launcher package pins the platform packages to its own version', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  build({ version: VERSION, artifacts, out });
  const directory = path.join(out, 'packages', 'sysora');
  const manifest = readJson(directory, 'package.json');
  assert.equal(manifest.name, 'sysora');
  assert.equal(manifest.version, VERSION);
  assert.equal(manifest.private, undefined);
  assert.deepEqual(manifest.optionalDependencies, {
    '@sysora/cli-linux-arm64': VERSION,
    '@sysora/cli-linux-x64': VERSION,
  });
  assert.deepEqual(manifest.publishConfig, { access: 'public' });
  assert.deepEqual(manifest.os, ['linux']);
  assert.equal(manifest.scripts, undefined);
  for (const file of ['bin/sysora.js', 'lib/launch.js', 'lib/resolve.js', 'lib/platform.js']) {
    assert.ok(fs.existsSync(path.join(directory, file)), file);
  }
  assert.ok(fs.existsSync(path.join(directory, 'README.md')));
  assert.ok(fs.existsSync(path.join(directory, 'LICENSE')));
});

test('a tarball that does not match its checksum is refused', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const tarball = path.join(artifacts, `sysora-v${VERSION}-${TARGETS['linux-x64'].rustTarget}.tar.gz`);
  fs.appendFileSync(tarball, 'tampered');
  buildFails({ version: VERSION, artifacts, out }, /checksum mismatch/);
});

test('a missing artifact is refused', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION, { skip: ['linux-arm64'] });
  buildFails({ version: VERSION, artifacts, out }, /missing release artifact/);
});

test('a missing checksum file is refused', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const tarball = path.join(artifacts, `sysora-v${VERSION}-${TARGETS['linux-x64'].rustTarget}.tar.gz`);
  fs.rmSync(`${tarball}.sha256`);
  buildFails({ version: VERSION, artifacts, out }, /missing checksum file/);
});

test('a binary built for the wrong architecture is refused', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION, {
    contents: { 'linux-x64': fakeBinary(TARGETS['linux-arm64'].elfMachine) },
  });
  buildFails({ version: VERSION, artifacts, out }, /targets ELF machine 183, expected 62/);
});

test('a file that is not an executable is refused', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION, { contents: { 'linux-x64': 'not a binary at all, just text' } });
  buildFails({ version: VERSION, artifacts, out }, /not an ELF executable/);
});

test('a binary that is a link to another file is refused', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION, { contents: { 'linux-x64': { symlinkTo: '/bin/sh' } } });
  buildFails({ version: VERSION, artifacts, out }, /is not a regular file/);
});

test('only 64-bit little-endian executables are accepted', (t) => {
  const { root } = workspace(t);
  const file = path.join(root, 'binary');
  fs.writeFileSync(file, fakeBinary(62, { elfClass: 1 }));
  assert.throws(() => checkElf(file, 62), /64-bit little-endian/);
  fs.writeFileSync(file, fakeBinary(62, { data: 2 }));
  assert.throws(() => checkElf(file, 62), /64-bit little-endian/);
  fs.writeFileSync(file, fakeBinary(62));
  assert.doesNotThrow(() => checkElf(file, 62));
  fs.writeFileSync(file, Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
  assert.throws(() => checkElf(file, 62), /not an ELF executable/);
});

test('versions that npm would reject or misread are refused', (t) => {
  const { artifacts, out } = workspace(t);
  for (const version of ['1.0', 'v1.0.0', '1.0.0+build.5', '01.0.0', '', '1.0.0-']) {
    buildFails({ version, artifacts, out }, /not a semantic version/);
  }
});

test('an output directory that already holds files is refused', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  fs.mkdirSync(out);
  fs.writeFileSync(path.join(out, 'stale'), 'x');
  buildFails({ version: VERSION, artifacts, out }, /is not empty/);
});

test('the command line needs all three options and rejects unknown ones', () => {
  assert.deepEqual(parseArguments(['--version', '1.0.0', '--artifacts', 'a', '--out', 'o']), {
    version: '1.0.0',
    artifacts: 'a',
    out: 'o',
  });
  assert.throws(() => parseArguments(['--version', '1.0.0']), BuildError);
  assert.throws(() => parseArguments(['--version', '1.0.0', '--version', '2.0.0']), BuildError);
  assert.throws(() => parseArguments(['--force', 'yes']), BuildError);
  assert.throws(() => parseArguments(['--version']), BuildError);
});

test('the script exits with status 1 and a message when a build fails', (t) => {
  const { artifacts, out } = workspace(t);
  const result = spawnSync(
    process.execPath,
    [SCRIPT, '--version', VERSION, '--artifacts', artifacts, '--out', out],
    { encoding: 'utf8' },
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /^build: missing release artifact/);
});

test('the script lists the packages it staged', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const result = spawnSync(
    process.execPath,
    [SCRIPT, '--version', VERSION, '--artifacts', artifacts, '--out', out],
    { encoding: 'utf8' },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /@sysora\/cli-linux-x64@0\.1\.0-alpha\.1 -> packages\/cli-linux-x64\n/);
  assert.match(result.stdout, /sysora@0\.1\.0-alpha\.1 -> packages\/sysora\n$/);
});
