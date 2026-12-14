'use strict';

const fs = require('node:fs');
const path = require('node:path');

const { lookup, platformKey, supportedKeys } = require('./platform');

class ResolveError extends Error {
  constructor(message) {
    super(message);
    this.name = 'ResolveError';
  }
}

function readVersion(manifestPath) {
  try {
    const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
    return typeof manifest.version === 'string' ? manifest.version : null;
  } catch {
    return null;
  }
}

function resolveBinary({
  platform = process.platform,
  arch = process.arch,
  resolve = require.resolve,
  expectedVersion = null,
} = {}) {
  const entry = lookup(platform, arch);
  if (entry === null) {
    const key = platformKey(platform, arch);
    const supported = supportedKeys().join(', ');
    throw new ResolveError(
      `no native binary is published for ${key}; supported platforms: ${supported}`,
    );
  }
  let manifestPath;
  try {
    manifestPath = resolve(`${entry.packageName}/package.json`);
  } catch (error) {
    if (error && error.code === 'MODULE_NOT_FOUND') {
      throw new ResolveError(
        `the package ${entry.packageName} is not installed; reinstall sysora with optional dependencies enabled (without --omit=optional or --no-optional)`,
      );
    }
    throw error;
  }
  const installed = readVersion(manifestPath);
  if (expectedVersion !== null && installed !== expectedVersion) {
    throw new ResolveError(
      `${entry.packageName} is version ${installed ?? 'unknown'} but sysora is version ${expectedVersion}; reinstall sysora`,
    );
  }
  return path.join(path.dirname(manifestPath), 'bin', 'sysora');
}

module.exports = { ResolveError, resolveBinary };
