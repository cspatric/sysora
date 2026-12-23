'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const test = require('node:test');

const {
  BuildError,
  MODELS_PATH,
  TARGETS,
  build,
  checkElf,
  parseArguments,
} = require('../scripts/build');
const { sha256, sha256Of } = require('../scripts/lib/digest');
const { PLATFORMS } = require('../sysora/lib/platform');
const { fakeBinary, makeArtifacts, makeTempDir, packDirectory, removeDir } = require('./support');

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

test('static executables and static position independent executables are accepted', (t) => {
  const { root } = workspace(t);
  const file = path.join(root, 'binary');
  for (const type of [2, 3]) {
    fs.writeFileSync(file, fakeBinary(62, { type }));
    assert.doesNotThrow(() => checkElf(file, 62), `type ${type}`);
  }
});

test('an object file or a core file is not an executable', (t) => {
  const { root } = workspace(t);
  const file = path.join(root, 'binary');
  for (const type of [0, 1, 4]) {
    fs.writeFileSync(file, fakeBinary(62, { type }));
    assert.throws(() => checkElf(file, 62), /not an executable/, `type ${type}`);
  }
});

test('an executable that asks for a program interpreter is dynamically linked and refused', (t) => {
  const { root } = workspace(t);
  const file = path.join(root, 'binary');
  for (const type of [2, 3]) {
    fs.writeFileSync(file, fakeBinary(62, { type, programTypes: [6, 3, 1] }));
    assert.throws(() => checkElf(file, 62), /program interpreter/, `type ${type}`);
  }
});

test('a program header table that is missing or cut short is refused', (t) => {
  const { root } = workspace(t);
  const file = path.join(root, 'binary');
  fs.writeFileSync(file, fakeBinary(62, { programTypes: [] }));
  assert.throws(() => checkElf(file, 62), /no usable program header table/);
  fs.writeFileSync(file, fakeBinary(62, { programTypes: [1], declaredPrograms: 5 }));
  assert.throws(() => checkElf(file, 62), /truncated program header table/);
});

test('a dynamically linked binary stops the build', (t) => {
  const { artifacts, out } = workspace(t);
  const elfMachine = TARGETS['linux-x64'].elfMachine;
  makeArtifacts(artifacts, VERSION, {
    contents: { 'linux-x64': fakeBinary(elfMachine, { programTypes: [3, 1] }) },
  });
  buildFails({ version: VERSION, artifacts, out }, /program interpreter/);
});

test('an archive that reaches the binary through a linked directory is refused', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const target = TARGETS['linux-x64'];
  const name = `sysora-v${VERSION}-${target.rustTarget}`;
  const staging = fs.mkdtempSync(path.join(artifacts, '.link-'));
  fs.mkdirSync(path.join(staging, 'elsewhere'));
  fs.writeFileSync(path.join(staging, 'elsewhere', 'sysora'), fakeBinary(target.elfMachine), {
    mode: 0o755,
  });
  fs.symlinkSync('elsewhere', path.join(staging, name));
  packDirectory(path.join(artifacts, `${name}.tar.gz`), staging, name);
  buildFails({ version: VERSION, artifacts, out }, /does not contain/);
});

test('the manifest records the digest of each staged binary', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const manifest = build({ version: VERSION, artifacts, out });
  for (const [key, entry] of Object.entries(PLATFORMS)) {
    const recorded = manifest.packages.find((candidate) => candidate.name === entry.packageName);
    const staged = path.join(out, 'packages', `cli-${key}`, 'bin', 'sysora');
    assert.equal(recorded.binarySha256, sha256Of(staged));
  }
  assert.equal(manifest.packages.at(-1).binarySha256, undefined);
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

test('an output path that is a file is refused', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  fs.writeFileSync(out, 'not a directory');
  buildFails({ version: VERSION, artifacts, out }, /is not a directory/);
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

function writePack(root, { weights = Buffer.from('weights'), recorded, name = 'nano-memory.safetensors' } = {}) {
  const directory = path.join(root, 'pack');
  fs.mkdirSync(directory, { recursive: true });
  fs.writeFileSync(path.join(directory, 'nano-memory.safetensors'), weights);
  const digest = recorded ?? sha256(weights);
  fs.writeFileSync(
    path.join(directory, 'manifest.toml'),
    `schema = 1\nname = "test"\nversion = "0.1.0"\n\n[[model]]\nid = "nano-memory"\nfile = "${name}"\nsha256 = "${digest}"\n\n[model.input]\nwindow = 3\n`,
  );
  return directory;
}

test('a model pack is staged in every platform package and its digests recorded', (t) => {
  const { root, artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const models = writePack(root);
  fs.writeFileSync(path.join(models, 'NOTICE'), 'notice\n');
  fs.writeFileSync(path.join(models, 'stray.bin'), 'not listed\n');
  const manifest = build({ version: VERSION, artifacts, out, models });
  for (const key of Object.keys(PLATFORMS)) {
    const directory = path.join(out, 'packages', `cli-${key}`);
    const staged = path.join(directory, MODELS_PATH);
    assert.deepEqual(fs.readdirSync(staged).sort(), [
      'NOTICE',
      'manifest.toml',
      'nano-memory.safetensors',
    ]);
    assert.deepEqual(readJson(directory, 'package.json').files, ['bin', 'share']);
    const readme = fs.readFileSync(path.join(directory, 'README.md'), 'utf8');
    assert.match(readme, /model pack in `share\/sysora\/models`/);
    const entry = manifest.packages.find((item) => item.directory.endsWith(`cli-${key}`));
    assert.equal(entry.models.length, 3);
    for (const model of entry.models) {
      assert.equal(sha256Of(path.join(directory, model.path)), model.sha256);
    }
  }
  assert.equal(manifest.packages.at(-1).models, undefined);
});

test('the detached signature of a model pack is staged with it, byte for byte', (t) => {
  const { root, artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const models = writePack(root);
  const signature = `${'ab'.repeat(64)}\n`;
  fs.writeFileSync(path.join(models, 'manifest.toml.sig'), signature);
  const manifest = build({ version: VERSION, artifacts, out, models });
  for (const key of Object.keys(PLATFORMS)) {
    const directory = path.join(out, 'packages', `cli-${key}`);
    const staged = path.join(directory, MODELS_PATH);
    assert.deepEqual(fs.readdirSync(staged).sort(), [
      'manifest.toml',
      'manifest.toml.sig',
      'nano-memory.safetensors',
    ]);
    assert.equal(fs.readFileSync(path.join(staged, 'manifest.toml.sig'), 'utf8'), signature);
    const entry = manifest.packages.find((item) => item.directory.endsWith(`cli-${key}`));
    const recorded = entry.models.find((model) => model.path.endsWith('manifest.toml.sig'));
    assert.equal(recorded.sha256, sha256Of(path.join(staged, 'manifest.toml.sig')));
  }
});

test('a signature that is a link or a directory is refused before anything is staged', (t) => {
  const { root, artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const models = writePack(root);
  const signature = path.join(models, 'manifest.toml.sig');
  fs.mkdirSync(signature);
  buildFails({ version: VERSION, artifacts, out, models }, /signature of the model pack is not a regular file/);
  fs.rmdirSync(signature);
  fs.writeFileSync(path.join(root, 'elsewhere'), 'ab'.repeat(64));
  fs.symlinkSync(path.join(root, 'elsewhere'), signature);
  buildFails({ version: VERSION, artifacts, out, models }, /signature of the model pack is not a regular file/);
  assert.equal(fs.existsSync(out), false);
});

test('without a model pack the platform packages hold only the binary', (t) => {
  const { artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const manifest = build({ version: VERSION, artifacts, out });
  assert.ok(manifest.packages.every((entry) => entry.models === undefined));
  for (const key of Object.keys(PLATFORMS)) {
    const readme = fs.readFileSync(path.join(out, 'packages', `cli-${key}`, 'README.md'), 'utf8');
    assert.doesNotMatch(readme, /model pack/);
  }
});

test('a model pack that does not match its manifest is refused before anything is staged', (t) => {
  const cases = [
    [{ recorded: 'a'.repeat(64) }, /does not match the digest/],
    [{ name: '../escape.safetensors' }, /plain file name/],
    [{ name: 'missing.safetensors' }, /no weight file missing.safetensors/],
  ];
  for (const [options, pattern] of cases) {
    const { root, artifacts, out } = workspace(t);
    makeArtifacts(artifacts, VERSION);
    const models = writePack(root, options);
    buildFails({ version: VERSION, artifacts, out, models }, pattern);
    assert.equal(fs.existsSync(out), false);
  }
});

test('a model pack whose weights are a link or that lists no model is refused', (t) => {
  const { root, artifacts, out } = workspace(t);
  makeArtifacts(artifacts, VERSION);
  const models = writePack(root);
  const weights = path.join(models, 'nano-memory.safetensors');
  fs.renameSync(weights, path.join(root, 'elsewhere'));
  fs.symlinkSync(path.join(root, 'elsewhere'), weights);
  buildFails({ version: VERSION, artifacts, out, models }, /not a regular file/);
  fs.writeFileSync(path.join(models, 'manifest.toml'), 'schema = 1\n');
  buildFails({ version: VERSION, artifacts, out, models }, /lists no model/);
});

test('the models option is optional and given once', () => {
  const base = ['--version', VERSION, '--artifacts', 'a', '--out', 'o'];
  assert.equal(parseArguments(base).models, undefined);
  assert.equal(parseArguments([...base, '--models', 'm']).models, 'm');
  assert.throws(() => parseArguments([...base, '--models', 'm', '--models', 'n']), BuildError);
});
