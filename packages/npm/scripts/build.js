#!/usr/bin/env node
'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const { PLATFORMS } = require('../sysora/lib/platform');
const { sha256, sha256Of } = require('./lib/digest');
const { isValidVersion } = require('./lib/version');

const SOURCE_PACKAGE = path.join(__dirname, '..', 'sysora');
const REPOSITORY_ROOT = path.join(__dirname, '..', '..', '..');
const MAIN_NAME = 'sysora';
const BINARY_NAME = 'sysora';
const MANIFEST_NAME = 'npm-manifest.json';
const USAGE =
  'usage: build.js --version <semver> --artifacts <directory> --out <directory> [--models <directory>]';
const MODELS_PATH = path.join('share', 'sysora', 'models');
const PACK_MANIFEST = 'manifest.toml';
const PACK_NOTICE = 'NOTICE';
const PACK_SIGNATURE = 'manifest.toml.sig';
const PACK_FILE_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const ELF_MAGIC = Buffer.from([0x7f, 0x45, 0x4c, 0x46]);
const ELF_HEADER_BYTES = 64;
const ELF_CLASS_OFFSET = 4;
const ELF_DATA_OFFSET = 5;
const ELF_TYPE_OFFSET = 16;
const ELF_MACHINE_OFFSET = 18;
const ELF_PROGRAM_TABLE_OFFSET = 32;
const ELF_PROGRAM_ENTRY_SIZE_OFFSET = 54;
const ELF_PROGRAM_COUNT_OFFSET = 56;
const ELF_CLASS_64 = 2;
const ELF_LITTLE_ENDIAN = 1;
const ELF_TYPES_THAT_RUN = new Set([2, 3]);
const PROGRAM_TYPE_INTERPRETER = 3;
const MAX_PROGRAM_HEADERS = 256;
const EXECUTABLE_MODE = 0o755;

const TARGETS = Object.freeze({
  'linux-x64': Object.freeze({ rustTarget: 'x86_64-unknown-linux-musl', elfMachine: 62 }),
  'linux-arm64': Object.freeze({ rustTarget: 'aarch64-unknown-linux-musl', elfMachine: 183 }),
});

const SHARED_FIELDS = Object.freeze(['license', 'homepage', 'bugs', 'keywords']);

class BuildError extends Error {
  constructor(message) {
    super(message);
    this.name = 'BuildError';
  }
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

function writeJson(file, value) {
  fs.writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}

function copyTree(source, destination) {
  fs.mkdirSync(destination, { recursive: true });
  for (const entry of fs.readdirSync(source, { withFileTypes: true })) {
    const from = path.join(source, entry.name);
    const to = path.join(destination, entry.name);
    if (entry.isDirectory()) {
      copyTree(from, to);
    } else {
      fs.copyFileSync(from, to);
      fs.chmodSync(to, fs.statSync(from).mode & 0o777);
    }
  }
}

function expectedDigest(checksumFile) {
  const [digest] = fs.readFileSync(checksumFile, 'utf8').trim().split(/\s+/);
  if (!/^[0-9a-f]{64}$/.test(digest ?? '')) {
    throw new BuildError(`${checksumFile} does not hold a SHA-256 digest`);
  }
  return digest;
}

function readVerified(tarball) {
  const checksumFile = `${tarball}.sha256`;
  if (!fs.existsSync(tarball)) {
    throw new BuildError(`missing release artifact ${tarball}`);
  }
  if (!fs.existsSync(checksumFile)) {
    throw new BuildError(`missing checksum file ${checksumFile}`);
  }
  const bytes = fs.readFileSync(tarball);
  const digest = sha256(bytes);
  if (digest !== expectedDigest(checksumFile)) {
    throw new BuildError(`checksum mismatch for ${tarball}`);
  }
  return { bytes, digest };
}

function extractMember({ bytes, tarball, member, destination }) {
  fs.mkdirSync(destination, { recursive: true });
  const result = spawnSync(
    'tar',
    ['-xzf', '-', '-C', destination, '--no-same-owner', '--no-same-permissions', '--', member],
    { input: bytes, encoding: 'utf8' },
  );
  if (result.error) {
    throw new BuildError(`could not extract ${tarball}: ${result.error.message}`);
  }
  if (result.status !== 0) {
    if (/Not found in archive/.test(result.stderr)) {
      throw new BuildError(`${tarball} does not contain ${member}`);
    }
    throw new BuildError(`could not extract ${tarball}: ${result.stderr.trim()}`);
  }
}

function readAt(descriptor, length, position) {
  const buffer = Buffer.alloc(length);
  const read = fs.readSync(descriptor, buffer, 0, length, position);
  return read === length ? buffer : null;
}

function checkProgramHeaders(binary, descriptor, header) {
  const offset = Number(header.readBigUInt64LE(ELF_PROGRAM_TABLE_OFFSET));
  const entrySize = header.readUInt16LE(ELF_PROGRAM_ENTRY_SIZE_OFFSET);
  const count = header.readUInt16LE(ELF_PROGRAM_COUNT_OFFSET);
  if (!Number.isSafeInteger(offset) || entrySize < 4 || count === 0 || count > MAX_PROGRAM_HEADERS) {
    throw new BuildError(`${binary} has no usable program header table`);
  }
  const table = readAt(descriptor, entrySize * count, offset);
  if (table === null) {
    throw new BuildError(`${binary} has a truncated program header table`);
  }
  for (let index = 0; index < count; index += 1) {
    if (table.readUInt32LE(index * entrySize) === PROGRAM_TYPE_INTERPRETER) {
      throw new BuildError(
        `${binary} asks for a program interpreter, so it is dynamically linked and not a static build`,
      );
    }
  }
}

function checkElf(binary, expectedMachine) {
  const descriptor = fs.openSync(binary, 'r');
  try {
    const header = readAt(descriptor, ELF_HEADER_BYTES, 0);
    if (header === null || !header.subarray(0, ELF_MAGIC.length).equals(ELF_MAGIC)) {
      throw new BuildError(`${binary} is not an ELF executable`);
    }
    if (header[ELF_CLASS_OFFSET] !== ELF_CLASS_64 || header[ELF_DATA_OFFSET] !== ELF_LITTLE_ENDIAN) {
      throw new BuildError(`${binary} is not a 64-bit little-endian ELF executable`);
    }
    const machine = header.readUInt16LE(ELF_MACHINE_OFFSET);
    if (machine !== expectedMachine) {
      throw new BuildError(`${binary} targets ELF machine ${machine}, expected ${expectedMachine}`);
    }
    if (!ELF_TYPES_THAT_RUN.has(header.readUInt16LE(ELF_TYPE_OFFSET))) {
      throw new BuildError(`${binary} is an ELF file that is not an executable`);
    }
    checkProgramHeaders(binary, descriptor, header);
  } finally {
    fs.closeSync(descriptor);
  }
}

function sharedMetadata(template) {
  const metadata = {};
  for (const field of SHARED_FIELDS) {
    if (template[field] !== undefined) {
      metadata[field] = template[field];
    }
  }
  const { directory: _directory, ...repository } = template.repository;
  metadata.repository = repository;
  return metadata;
}

function copyLicense(directory) {
  fs.copyFileSync(path.join(REPOSITORY_ROOT, 'LICENSE'), path.join(directory, 'LICENSE'));
}

function regularFile(file, what) {
  const info = fs.lstatSync(file, { throwIfNoEntry: false });
  if (info === undefined) {
    throw new BuildError(`the model pack has no ${what} at ${file}`);
  }
  if (!info.isFile()) {
    throw new BuildError(`${what} of the model pack is not a regular file: ${file}`);
  }
}

function packEntries(text, manifestFile) {
  const entries = [];
  let current = null;
  for (const raw of text.split('\n')) {
    const line = raw.trim();
    if (line === '[[model]]') {
      current = {};
      entries.push(current);
      continue;
    }
    if (line.startsWith('[')) {
      current = line.startsWith('[model.') ? current : null;
      continue;
    }
    const match = /^(file|sha256)\s*=\s*"([^"]*)"$/.exec(line);
    if (current !== null && match !== null && !line.startsWith('[')) {
      current[match[1]] = match[2];
    }
  }
  if (entries.length === 0) {
    throw new BuildError(`${manifestFile} lists no model`);
  }
  for (const entry of entries) {
    if (!PACK_FILE_NAME.test(entry.file ?? '') || !/^[0-9a-f]{64}$/.test(entry.sha256 ?? '')) {
      throw new BuildError(
        `${manifestFile} has a model without a plain file name and a SHA-256 digest`,
      );
    }
  }
  return entries;
}

function readPack(directory) {
  const source = path.resolve(directory);
  const manifestFile = path.join(source, PACK_MANIFEST);
  regularFile(manifestFile, 'manifest');
  const entries = packEntries(fs.readFileSync(manifestFile, 'utf8'), manifestFile);
  const files = [PACK_MANIFEST];
  for (const entry of entries) {
    const file = path.join(source, entry.file);
    regularFile(file, `weight file ${entry.file}`);
    if (sha256Of(file) !== entry.sha256) {
      throw new BuildError(`${entry.file} does not match the digest in ${manifestFile}`);
    }
    files.push(entry.file);
  }
  for (const [name, label] of [
    [PACK_NOTICE, 'notice'],
    [PACK_SIGNATURE, 'signature'],
  ]) {
    if (fs.existsSync(path.join(source, name))) {
      regularFile(path.join(source, name), label);
      files.push(name);
    }
  }
  return { source, files: [...new Set(files)] };
}

function stagePack(pack, directory) {
  const target = path.join(directory, MODELS_PATH);
  fs.mkdirSync(target, { recursive: true });
  return pack.files.map((name) => {
    const staged = path.join(target, name);
    fs.copyFileSync(path.join(pack.source, name), staged);
    fs.chmodSync(staged, 0o644);
    return { path: path.join(MODELS_PATH, name), sha256: sha256Of(staged) };
  });
}

function platformManifest({ entry, version, template, withModels }) {
  return {
    name: entry.packageName,
    version,
    description: `Native sysora binary for ${entry.os}-${entry.cpu}. Install the sysora package instead of this one.`,
    ...sharedMetadata(template),
    os: [entry.os],
    cpu: [entry.cpu],
    files: withModels ? ['bin', 'share'] : ['bin'],
    preferUnplugged: true,
    publishConfig: { access: 'public' },
  };
}

function platformReadme(entry, withModels) {
  const pack = withModels
    ? ' It also carries a model pack in `share/sysora/models`, which the binary loads when its configuration leaves `models.dir` at a default that does not exist.'
    : '';
  return `# ${entry.packageName}\n\nThe native sysora binary for ${entry.os}-${entry.cpu}, statically linked.${pack} It is installed by the \`sysora\` package and is not meant to be installed on its own.\n`;
}

function stagePlatform({ key, version, artifacts, workDir, outDir, template, pack }) {
  const entry = PLATFORMS[key];
  const target = TARGETS[key];
  const name = `sysora-v${version}-${target.rustTarget}`;
  const tarball = path.join(artifacts, `${name}.tar.gz`);
  const { bytes, digest: tarballSha256 } = readVerified(tarball);
  const member = `${name}/${BINARY_NAME}`;
  const unpacked = path.join(workDir, key);
  extractMember({ bytes, tarball, member, destination: unpacked });
  const binary = path.join(unpacked, name, BINARY_NAME);
  const info = fs.lstatSync(binary, { throwIfNoEntry: false });
  if (info === undefined) {
    throw new BuildError(`${tarball} does not contain ${member}`);
  }
  if (!info.isFile()) {
    throw new BuildError(`${member} in ${tarball} is not a regular file`);
  }
  checkElf(binary, target.elfMachine);
  const directory = path.join(outDir, 'packages', `cli-${key}`);
  const staged = path.join(directory, 'bin', BINARY_NAME);
  fs.mkdirSync(path.dirname(staged), { recursive: true });
  fs.copyFileSync(binary, staged);
  fs.chmodSync(staged, EXECUTABLE_MODE);
  copyLicense(directory);
  const models = pack === null ? null : stagePack(pack, directory);
  fs.writeFileSync(path.join(directory, 'README.md'), platformReadme(entry, models !== null));
  writeJson(
    path.join(directory, 'package.json'),
    platformManifest({ entry, version, template, withModels: models !== null }),
  );
  return {
    name: entry.packageName,
    version,
    directory: path.relative(outDir, directory),
    binarySha256: sha256Of(staged),
    tarballSha256,
    ...(models === null ? {} : { models }),
  };
}

function stageMain({ version, outDir, template }) {
  const directory = path.join(outDir, 'packages', MAIN_NAME);
  for (const entry of ['bin', 'lib']) {
    copyTree(path.join(SOURCE_PACKAGE, entry), path.join(directory, entry));
  }
  fs.copyFileSync(path.join(SOURCE_PACKAGE, 'README.md'), path.join(directory, 'README.md'));
  copyLicense(directory);
  const { private: _private, ...manifest } = template;
  manifest.version = version;
  manifest.optionalDependencies = Object.fromEntries(
    Object.values(PLATFORMS)
      .map((entry) => [entry.packageName, version])
      .sort(([left], [right]) => left.localeCompare(right)),
  );
  manifest.publishConfig = { access: 'public' };
  writeJson(path.join(directory, 'package.json'), manifest);
  return { name: MAIN_NAME, version, directory: path.relative(outDir, directory) };
}

function prepareOutput(outDir) {
  const info = fs.statSync(outDir, { throwIfNoEntry: false });
  if (info !== undefined && !info.isDirectory()) {
    throw new BuildError(`the output path ${outDir} is not a directory`);
  }
  if (info !== undefined && fs.readdirSync(outDir).length > 0) {
    throw new BuildError(`the output directory ${outDir} is not empty`);
  }
  fs.mkdirSync(outDir, { recursive: true });
}

function build({ version, artifacts, out, models }) {
  if (!isValidVersion(version)) {
    throw new BuildError(`${version} is not a semantic version without build metadata`);
  }
  const outDir = path.resolve(out);
  const artifactDir = path.resolve(artifacts);
  const pack = models === undefined ? null : readPack(models);
  prepareOutput(outDir);
  const template = readJson(path.join(SOURCE_PACKAGE, 'package.json'));
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'sysora-npm-build-'));
  try {
    const platforms = Object.keys(PLATFORMS).map((key) =>
      stagePlatform({ key, version, artifacts: artifactDir, workDir, outDir, template, pack }),
    );
    const main = stageMain({ version, outDir, template });
    const manifest = { version, packages: [...platforms, main] };
    writeJson(path.join(outDir, MANIFEST_NAME), manifest);
    return manifest;
  } finally {
    fs.rmSync(workDir, { recursive: true, force: true });
  }
}

function parseArguments(argv) {
  const required = ['--version', '--artifacts', '--out'];
  const accepted = new Set([...required, '--models']);
  const values = {};
  for (let index = 0; index < argv.length; index += 2) {
    const flag = argv[index];
    const value = argv[index + 1];
    if (!accepted.has(flag) || value === undefined || Object.hasOwn(values, flag.slice(2))) {
      throw new BuildError(USAGE);
    }
    values[flag.slice(2)] = value;
  }
  if (!required.every((flag) => Object.hasOwn(values, flag.slice(2)))) {
    throw new BuildError(USAGE);
  }
  return values;
}

function main(argv) {
  try {
    const manifest = build(parseArguments(argv));
    for (const entry of manifest.packages) {
      process.stdout.write(`${entry.name}@${entry.version} -> ${entry.directory}\n`);
    }
    return 0;
  } catch (error) {
    if (error instanceof BuildError) {
      process.stderr.write(`build: ${error.message}\n`);
      return 1;
    }
    throw error;
  }
}

if (require.main === module) {
  process.exitCode = main(process.argv.slice(2));
}

module.exports = {
  BuildError,
  MANIFEST_NAME,
  MODELS_PATH,
  TARGETS,
  build,
  checkElf,
  main,
  parseArguments,
  readPack,
};
