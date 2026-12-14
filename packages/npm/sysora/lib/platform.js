'use strict';

const PLATFORMS = Object.freeze({
  'linux-x64': Object.freeze({
    os: 'linux',
    cpu: 'x64',
    packageName: '@sysora/cli-linux-x64',
  }),
  'linux-arm64': Object.freeze({
    os: 'linux',
    cpu: 'arm64',
    packageName: '@sysora/cli-linux-arm64',
  }),
});

function platformKey(platform, arch) {
  return `${platform}-${arch}`;
}

function lookup(platform, arch) {
  const key = platformKey(platform, arch);
  return Object.hasOwn(PLATFORMS, key) ? PLATFORMS[key] : null;
}

function supportedKeys() {
  return Object.keys(PLATFORMS);
}

module.exports = { PLATFORMS, lookup, platformKey, supportedKeys };
