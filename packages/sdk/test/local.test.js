import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import * as sdk from '../src/index.js';
import { requestBytes } from '../src/wire.js';
import { certificates, identityFile, identityText, opensslMissing, tempDir } from './support.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.join(here, '..');
const { Client, DEFAULT_LIMITS, HARD_LIMITS, loadIdentity, parseIdentity, resolveLimits } = sdk;

test('the default limits are valid, inside every ceiling and frozen', () => {
  const limits = resolveLimits();
  assert.deepEqual(limits, DEFAULT_LIMITS);
  for (const [key, value] of Object.entries(limits)) {
    assert.ok(value <= HARD_LIMITS[key], key);
  }
  assert.equal(Object.isFrozen(limits), true);
  assert.equal(DEFAULT_LIMITS.pageSize, 100);
  assert.equal(DEFAULT_LIMITS.maxItems, 10_000);
  assert.equal(DEFAULT_LIMITS.maxBodyBytes, 16 * 1024 * 1024);
  assert.equal(DEFAULT_LIMITS.followIntervalMs, 5_000);
  assert.equal(sdk.MIN_FOLLOW_INTERVAL_MS, 500);
});

test('every limit refuses zero, the wrong type and anything above its ceiling', () => {
  for (const key of Object.keys(DEFAULT_LIMITS)) {
    for (const value of [0, -1, 1.5, '5', null, NaN, Infinity, HARD_LIMITS[key] + 1]) {
      assert.throws(() => resolveLimits({ [key]: value }), { code: 'config' }, `${key} ${String(value)}`);
    }
    assert.equal(resolveLimits({ [key]: HARD_LIMITS[key] })[key], HARD_LIMITS[key]);
  }
  assert.throws(() => resolveLimits({ followIntervalMs: 499 }), { code: 'config' });
  assert.equal(resolveLimits({ followIntervalMs: 500 }).followIntervalMs, 500);
  assert.throws(() => resolveLimits({ pageSizee: 5 }), { code: 'config' });
  assert.throws(() => resolveLimits({ __proto__: null, toString: 1 }), { code: 'config' });
  for (const bad of [null, 5, 'x', []]) {
    assert.throws(() => resolveLimits(bad), { code: 'config' });
  }
});

test('the identity of the Rust client is read from its PEM blocks', { skip: opensslMissing }, async (t) => {
  const certs = certificates(t);
  const identity = parseIdentity(identityText(certs));
  assert.equal(identity.hostId, 'op_test');
  assert.equal(identity.tenant, 'acme');
  assert.equal(identity.hubPin, certs.hub.pin);
  assert.match(identity.fingerprint, /^[0-9a-f]{64}$/);
  assert.ok(identity.notAfterMs > identity.renewAfterMs);
  const loaded = await loadIdentity(identityFile(certs));
  assert.equal(loaded.fingerprint, identity.fingerprint);
  assert.throws(() => new sdk.Identity({}, {}, {}), { code: 'config' });
});

test('an identity that is incomplete or inconsistent is refused with a reason', { skip: opensslMissing }, (t) => {
  const certs = certificates(t);
  const good = identityText(certs);
  const blocks = good.match(/-----BEGIN [A-Z ]+-----[\s\S]*?-----END [A-Z ]+-----\r\n/g);
  const without = (label) => blocks.filter((block) => !block.includes(`BEGIN ${label}`)).join('');
  assert.throws(() => parseIdentity(without('SYSORA IDENTITY')), /no metadata/);
  assert.throws(() => parseIdentity(without('PRIVATE KEY')), /no private key/);
  assert.throws(() => parseIdentity(without('CERTIFICATE')), /no certificate/);
  assert.throws(() => parseIdentity(''), { code: 'config' });
  assert.throws(() => parseIdentity(5), { code: 'config' });
  assert.throws(() => parseIdentity(identityText(certs, { pin: 'abc' })), /hub_pin/);
  assert.throws(() => parseIdentity(identityText(certs, { tenant: 'a b' })), /tenant/);
  assert.throws(() => parseIdentity(identityText(certs, { hostId: '' })), /host_id/);
  const swapped = good.replace(
    /(-----BEGIN PRIVATE KEY-----)[\s\S]*?(-----END PRIVATE KEY-----)/,
    `$1\r\n${certs.forged.keyPem.replace(/-----[A-Z ]+-----/g, '').replace(/\s+/g, '')}\r\n$2`,
  );
  assert.throws(() => parseIdentity(swapped), /does not belong to the certificate/);
});

test('an identity file that others can read, that is too big or that is not a file is refused', { skip: opensslMissing }, async (t) => {
  const certs = certificates(t);
  await assert.rejects(loadIdentity(identityFile(certs, {}, 0o644)), /readable by other users/);
  await assert.rejects(loadIdentity(identityFile(certs, {}, 0o640)), /readable by other users/);
  const big = path.join(certs.dir, 'big.pem');
  fs.writeFileSync(big, 'x'.repeat(70 * 1024), { mode: 0o600 });
  await assert.rejects(loadIdentity(big), /larger than/);
  await assert.rejects(loadIdentity(certs.dir), { code: 'config' });
  await assert.rejects(loadIdentity(path.join(certs.dir, 'missing.pem')), /cannot open/);
});

test('the client has no way to write: its methods read, and the only request it can build is a GET', () => {
  const names = Object.getOwnPropertyNames(Client.prototype).filter((name) => name !== 'constructor');
  for (const name of names) {
    assert.ok(!/^(post|put|patch|delete|create|enroll|revoke|write|send|update|set|remove|notify)/i.test(name), name);
  }
  assert.deepEqual(
    names.sort(),
    [
      'caseFile', 'credentialTenant', 'follow', 'host', 'hostStatus', 'hosts', 'hostsPage', 'incident',
      'incidents', 'incidentsPage', 'limits', 'status', 'target', 'tenant', 'tenants', 'toJSON',
      'withLimits', 'withTenant',
    ],
  );
  assert.ok(requestBytes('/v1/status', 'hub').toString('latin1').startsWith('GET /v1/status HTTP/1.1\r\n'));
  for (const file of fs.readdirSync(path.join(root, 'src'))) {
    const source = fs.readFileSync(path.join(root, 'src', file), 'utf8');
    assert.ok(!/['"`](POST|PUT|PATCH|DELETE|OPTIONS|HEAD)\b/.test(source), file);
    assert.ok(!/\bmethod\s*:/.test(source), file);
    assert.ok(!/(?<![#.\w])fetch\s*\(|node:http|XMLHttpRequest/.test(source), file);
  }
});

test('the source has no comment and no dependency, and the manifest declares none', () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  for (const field of ['dependencies', 'optionalDependencies', 'peerDependencies', 'devDependencies', 'scripts', 'bin']) {
    assert.equal(manifest[field], undefined, field);
  }
  assert.equal(manifest.type, 'module');
  assert.equal(manifest.engines.node, '>=20');
  assert.equal(manifest.license, 'Apache-2.0');
  for (const file of fs.readdirSync(path.join(root, 'src'))) {
    const source = fs.readFileSync(path.join(root, 'src', file), 'utf8');
    assert.ok(!/^\s*(\/\/|\/\*|\*)/m.test(source), `${file} has a comment`);
    for (const match of source.matchAll(/from '([^']+)'/g)) {
      assert.ok(match[1].startsWith('node:') || match[1].startsWith('./'), `${file} imports ${match[1]}`);
    }
  }
  assert.equal(
    fs.readFileSync(path.join(root, 'LICENSE'), 'utf8'),
    fs.readFileSync(path.join(root, '..', '..', 'LICENSE'), 'utf8'),
  );
});

test('every export and every method is declared in the hand-written types', () => {
  const declarations = fs.readFileSync(path.join(root, 'types', 'index.d.ts'), 'utf8');
  for (const name of Object.keys(sdk)) {
    assert.match(declarations, new RegExp(`export (declare )?(class|function|const) ${name}\\b`), name);
  }
  const declared = declarations.slice(declarations.indexOf('export declare class Client'));
  for (const name of Object.getOwnPropertyNames(Client.prototype)) {
    if (name !== 'constructor') {
      assert.match(declared, new RegExp(`\\b${name}[(:]`), name);
    }
  }
  for (const name of Object.getOwnPropertyNames(sdk.Follower.prototype)) {
    if (name !== 'constructor') {
      assert.match(declarations, new RegExp(`\\b${name}[(:]`), name);
    }
  }
  assert.ok(!/\/\*|\/\/ /.test(declarations));
});

function npmCommand() {
  const bin = path.dirname(process.execPath);
  const cli = path.join(bin, '..', 'lib', 'node_modules', 'npm', 'bin', 'npm-cli.js');
  if (fs.existsSync(cli)) {
    return [process.execPath, [cli]];
  }
  try {
    execFileSync('npm', ['--version'], { stdio: 'ignore' });
    return ['npm', []];
  } catch {
    return null;
  }
}

test('npm pack builds a tarball with the sources, the types, the readme and the licence only', { skip: npmCommand() ? false : 'npm is not installed' }, (t) => {
  const [command, prefix] = npmCommand();
  const home = tempDir(t);
  const user = path.join(home, 'user.npmrc');
  const global = path.join(home, 'global.npmrc');
  fs.writeFileSync(user, '');
  fs.writeFileSync(global, '');
  const output = execFileSync(command, [...prefix, 'pack', '--dry-run', '--json', '--ignore-scripts'], {
    cwd: root,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
    env: {
      PATH: process.env.PATH,
      HOME: home,
      npm_config_userconfig: user,
      npm_config_globalconfig: global,
      npm_config_cache: path.join(home, 'cache'),
      npm_config_update_notifier: 'false',
      npm_config_audit: 'false',
      npm_config_fund: 'false',
      npm_config_loglevel: 'error',
    },
  });
  const [pack] = JSON.parse(output);
  assert.equal(pack.name, '@sysora/sdk');
  const files = pack.files.map((file) => file.path).sort();
  const expected = [
    'LICENSE',
    'README.md',
    'package.json',
    'types/index.d.ts',
    ...fs.readdirSync(path.join(root, 'src')).map((file) => `src/${file}`),
  ].sort();
  assert.deepEqual(files, expected);
  assert.ok(files.every((file) => !file.startsWith('test/') && !file.endsWith('.pem')));
  assert.ok(pack.size < 60_000, String(pack.size));
});
