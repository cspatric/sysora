#!/usr/bin/env node
'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const { PLATFORMS } = require('../sysora/lib/platform');
const { isValidVersion } = require('./lib/version');

const SOURCE_PACKAGE = path.join(__dirname, '..', 'sysora');
const REPOSITORY_ROOT = path.join(__dirname, '..', '..', '..');
const MAIN_NAME = 'sysora';
const BINARY_NAME = 'sysora';
const MANIFEST_NAME = 'npm-manifest.json';
const USAGE = 'usage: build.js --version <semver> --artifacts <directory> --out <directory>';
const ELF_MAGIC = Buffer.from([0x7f, 0x45, 0x4c, 0x46]);
const ELF_HEADER_BYTES = 20;
const ELF_CLASS_OFFSET = 4;
const ELF_DATA_OFFSET = 5;
const ELF_MACHINE_OFFSET = 18;
const ELF_CLASS_64 = 2;
const ELF_LITTLE_ENDIAN = 1;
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

function sha256Of(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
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

function verifyTarball(tarball) {
  const checksumFile = `${tarball}.sha256`;
  if (!fs.existsSync(tarball)) {
    throw new BuildError(`missing release artifact ${tarball}`);
  }
  if (!fs.existsSync(checksumFile)) {
    throw new BuildError(`missing checksum file ${checksumFile}`);
  }
  const actual = sha256Of(tarball);
  if (actual !== expectedDigest(checksumFile)) {
    throw new BuildError(`checksum mismatch for ${tarball}`);
  }
  return actual;
}

function extract(tarball, destination) {
  fs.mkdirSync(destination, { recursive: true });
  const result = spawnSync('tar', ['-xzf', tarball, '-C', destination], { encoding: 'utf8' });
  if (result.error || result.status !== 0) {
    const reason = result.error ? result.error.message : result.stderr.trim();
    throw new BuildError(`could not extract ${tarball}: ${reason}`);
  }
}

function checkElf(binary, expectedMachine) {
  const header = Buffer.alloc(ELF_HEADER_BYTES);
  const descriptor = fs.openSync(binary, 'r');
  let read;
  try {
    read = fs.readSync(descriptor, header, 0, ELF_HEADER_BYTES, 0);
  } finally {
    fs.closeSync(descriptor);
  }
  if (read < ELF_HEADER_BYTES || !header.subarray(0, ELF_MAGIC.length).equals(ELF_MAGIC)) {
    throw new BuildError(`${binary} is not an ELF executable`);
  }
  if (header[ELF_CLASS_OFFSET] !== ELF_CLASS_64 || header[ELF_DATA_OFFSET] !== ELF_LITTLE_ENDIAN) {
    throw new BuildError(`${binary} is not a 64-bit little-endian ELF executable`);
  }
  const machine = header.readUInt16LE(ELF_MACHINE_OFFSET);
  if (machine !== expectedMachine) {
    throw new BuildError(`${binary} targets ELF machine ${machine}, expected ${expectedMachine}`);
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

function platformManifest({ entry, version, template }) {
  return {
    name: entry.packageName,
    version,
    description: `Native sysora binary for ${entry.os}-${entry.cpu}. Install the sysora package instead of this one.`,
    ...sharedMetadata(template),
    os: [entry.os],
    cpu: [entry.cpu],
    files: ['bin'],
    preferUnplugged: true,
    publishConfig: { access: 'public' },
  };
}

function platformReadme(entry) {
  return `# ${entry.packageName}\n\nThe native sysora binary for ${entry.os}-${entry.cpu}, statically linked. It is installed by the \`sysora\` package and is not meant to be installed on its own.\n`;
}

function stagePlatform({ key, version, artifacts, workDir, outDir, template }) {
  const entry = PLATFORMS[key];
  const target = TARGETS[key];
  const name = `sysora-v${version}-${target.rustTarget}`;
  const tarball = path.join(artifacts, `${name}.tar.gz`);
  const tarballSha256 = verifyTarball(tarball);
  const unpacked = path.join(workDir, key);
  extract(tarball, unpacked);
  const binary = path.join(unpacked, name, BINARY_NAME);
  const info = fs.lstatSync(binary, { throwIfNoEntry: false });
  if (info === undefined) {
    throw new BuildError(`${tarball} does not contain ${name}/${BINARY_NAME}`);
  }
  if (!info.isFile()) {
    throw new BuildError(`${name}/${BINARY_NAME} in ${tarball} is not a regular file`);
  }
  checkElf(binary, target.elfMachine);
  const directory = path.join(outDir, 'packages', `cli-${key}`);
  const staged = path.join(directory, 'bin', BINARY_NAME);
  fs.mkdirSync(path.dirname(staged), { recursive: true });
  fs.copyFileSync(binary, staged);
  fs.chmodSync(staged, EXECUTABLE_MODE);
  copyLicense(directory);
  fs.writeFileSync(path.join(directory, 'README.md'), platformReadme(entry));
  writeJson(path.join(directory, 'package.json'), platformManifest({ entry, version, template }));
  return {
    name: entry.packageName,
    version,
    directory: path.relative(outDir, directory),
    binarySha256: sha256Of(binary),
    tarballSha256,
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
  if (fs.existsSync(outDir) && fs.readdirSync(outDir).length > 0) {
    throw new BuildError(`the output directory ${outDir} is not empty`);
  }
  fs.mkdirSync(outDir, { recursive: true });
}

function build({ version, artifacts, out }) {
  if (!isValidVersion(version)) {
    throw new BuildError(`${version} is not a semantic version without build metadata`);
  }
  const outDir = path.resolve(out);
  const artifactDir = path.resolve(artifacts);
  prepareOutput(outDir);
  const template = readJson(path.join(SOURCE_PACKAGE, 'package.json'));
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'sysora-npm-build-'));
  try {
    const platforms = Object.keys(PLATFORMS).map((key) =>
      stagePlatform({ key, version, artifacts: artifactDir, workDir, outDir, template }),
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
  const accepted = new Set(['--version', '--artifacts', '--out']);
  const values = {};
  for (let index = 0; index < argv.length; index += 2) {
    const flag = argv[index];
    const value = argv[index + 1];
    if (!accepted.has(flag) || value === undefined || Object.hasOwn(values, flag.slice(2))) {
      throw new BuildError(USAGE);
    }
    values[flag.slice(2)] = value;
  }
  if (![...accepted].every((flag) => Object.hasOwn(values, flag.slice(2)))) {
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

module.exports = { BuildError, MANIFEST_NAME, TARGETS, build, checkElf, main, parseArguments };
