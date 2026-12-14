'use strict';

const IDENTIFIER = String.raw`(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)`;
const SEMVER = new RegExp(
  String.raw`^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(${IDENTIFIER}(?:\.${IDENTIFIER})*))?$`,
);

function isValidVersion(version) {
  return typeof version === 'string' && SEMVER.test(version);
}

function isPrerelease(version) {
  return isValidVersion(version) && version.includes('-');
}

function distTag(version) {
  if (!isValidVersion(version)) {
    throw new Error(`${String(version)} is not a semantic version without build metadata`);
  }
  return isPrerelease(version) ? 'next' : 'latest';
}

module.exports = { distTag, isPrerelease, isValidVersion };
