'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const { distTag, isPrerelease, isValidVersion } = require('../scripts/lib/version');
const {
  PublishError,
  alreadyPublished,
  parseArguments,
  publish,
  publishArguments,
  readManifest,
} = require('../scripts/publish');
const { makeTempDir, removeDir } = require('./support');

const VERSION = '0.1.0-alpha.1';
const ACTIONS = { GITHUB_ACTIONS: 'true' };
const NOT_FOUND = { status: 1, stdout: '', stderr: 'npm error code E404\nnpm error 404 Not Found' };
const PACKAGES = [
  { name: '@sysora/cli-linux-x64', directory: 'packages/cli-linux-x64' },
  { name: '@sysora/cli-linux-arm64', directory: 'packages/cli-linux-arm64' },
  { name: 'sysora', directory: 'packages/sysora' },
];

function writeManifest(t, overrides = {}) {
  const root = makeTempDir();
  t.after(() => removeDir(root));
  const manifest = {
    version: VERSION,
    packages: PACKAGES.map((entry) => ({ ...entry, version: VERSION })),
    ...overrides,
  };
  const file = path.join(root, 'npm-manifest.json');
  fs.writeFileSync(file, JSON.stringify(manifest));
  return { root, file };
}

function fakeRegistry(root, { published = [], hiddenPolls = 0, failOn = null } = {}) {
  const specs = new Map(
    PACKAGES.map((entry) => [path.join(root, entry.directory), `${entry.name}@${VERSION}`]),
  );
  const visible = new Set(published.map((name) => `${name}@${VERSION}`));
  const hidden = new Map();
  const calls = [];
  const run = (command, args) => {
    calls.push({ command, args });
    if (args[0] === 'view') {
      const spec = args[1];
      if (hidden.has(spec)) {
        const remaining = hidden.get(spec);
        if (remaining > 0) {
          hidden.set(spec, remaining - 1);
          return NOT_FOUND;
        }
        hidden.delete(spec);
        visible.add(spec);
      }
      return visible.has(spec) ? { status: 0, stdout: `${VERSION}\n`, stderr: '' } : NOT_FOUND;
    }
    const spec = specs.get(args[1]);
    if (spec === failOn) {
      return { status: 1 };
    }
    hidden.set(spec, hiddenPolls);
    return { status: 0 };
  };
  return { calls, run };
}

function settings(file, overrides = {}) {
  return { manifest: file, dryRun: false, provenance: true, waitSeconds: 1800, ...overrides };
}

function harness(registry, environment = ACTIONS) {
  const log = [];
  const sleeps = [];
  return {
    log,
    sleeps,
    dependencies: {
      run: registry.run,
      log: (line) => log.push(line),
      sleep: async (milliseconds) => {
        sleeps.push(milliseconds);
      },
      environment,
    },
  };
}

function published(registry) {
  return registry.calls.filter((call) => call.args[0] === 'publish');
}

test('prereleases are published under next and releases under latest', () => {
  assert.equal(distTag('0.1.0'), 'latest');
  assert.equal(distTag('1.2.3'), 'latest');
  assert.equal(distTag('0.1.0-alpha.1'), 'next');
  assert.equal(distTag('1.0.0-rc.1'), 'next');
  for (const invalid of ['1.0', '', 'v1.0.0', '1.0.0+build', undefined]) {
    assert.throws(() => distTag(invalid));
  }
});

test('version validation follows semantic versioning', () => {
  for (const valid of ['0.0.0', '1.2.3', '1.0.0-alpha', '1.0.0-0A.is.legal', '1.0.0-x-y-z.--']) {
    assert.ok(isValidVersion(valid), valid);
  }
  for (const invalid of ['01.0.0', '1.0.0-01', '1.0.0-alpha..1', '1.0.0-', '1.0.0+x', ' 1.0.0']) {
    assert.ok(!isValidVersion(invalid), invalid);
  }
  assert.ok(isPrerelease('1.0.0-rc.1'));
  assert.ok(!isPrerelease('1.0.0'));
});

test('publish arguments carry the tag, public access and the requested modes', () => {
  assert.deepEqual(
    publishArguments({ directory: '/d', tag: 'next', provenance: true, dryRun: false }),
    ['publish', '/d', '--access', 'public', '--tag', 'next', '--provenance'],
  );
  assert.deepEqual(
    publishArguments({ directory: '/d', tag: 'latest', provenance: false, dryRun: true }),
    ['publish', '/d', '--access', 'public', '--tag', 'latest', '--dry-run'],
  );
});

test('the command line needs a manifest and rejects unknown options', () => {
  assert.deepEqual(parseArguments(['--manifest', 'm.json']), {
    manifest: 'm.json',
    dryRun: false,
    provenance: true,
    waitSeconds: 1800,
  });
  assert.deepEqual(
    parseArguments(['--manifest', 'm.json', '--dry-run', '--no-provenance', '--wait', '0']),
    { manifest: 'm.json', dryRun: true, provenance: false, waitSeconds: 0 },
  );
  assert.throws(() => parseArguments([]), PublishError);
  assert.throws(() => parseArguments(['--manifest']), PublishError);
  assert.throws(() => parseArguments(['--manifest', 'a', '--manifest', 'b']), PublishError);
  assert.throws(() => parseArguments(['--manifest', 'm.json', '--force']), PublishError);
  assert.throws(() => parseArguments(['--manifest', 'm.json', '--wait']), PublishError);
  assert.throws(() => parseArguments(['--manifest', 'm.json', '--wait', 'soon']), PublishError);
  assert.throws(() => parseArguments(['--manifest', 'm.json', '--wait', '-1']), PublishError);
});

test('a manifest whose packages disagree on the version is refused', (t) => {
  const { file } = writeManifest(t, {
    packages: [{ name: 'sysora', version: '9.9.9', directory: 'packages/sysora' }],
  });
  assert.throws(() => readManifest(file), PublishError);
});

test('a manifest without a valid version is refused', (t) => {
  const { file } = writeManifest(t, { version: 'latest' });
  assert.throws(() => readManifest(file), PublishError);
});

test('packages are published in manifest order under the right tag', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root);
  const { dependencies } = harness(registry);
  await publish(settings(file), dependencies);
  const calls = published(registry);
  assert.deepEqual(
    calls.map((call) => call.args[1]),
    PACKAGES.map((entry) => path.join(root, entry.directory)),
  );
  for (const call of calls) {
    assert.deepEqual(call.args.slice(2), ['--access', 'public', '--tag', 'next', '--provenance']);
  }
});

test('each package is served by the registry before the next one is published', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { hiddenPolls: 2 });
  const { dependencies, sleeps, log } = harness(registry);
  await publish(settings(file), dependencies);
  const events = registry.calls.map((call) =>
    call.args[0] === 'publish' ? `publish ${path.basename(call.args[1])}` : `view ${call.args[1]}`,
  );
  const launcherPublish = events.indexOf('publish sysora');
  const platformViews = events
    .slice(0, launcherPublish)
    .filter((event) => event.startsWith('view @sysora/cli-linux-arm64'));
  assert.ok(platformViews.length >= 3, events.join('\n'));
  assert.equal(sleeps.length, 6);
  assert.ok(sleeps.every((milliseconds) => milliseconds === 10000));
  assert.equal(log.filter((line) => line.endsWith('is available')).length, 3);
});

test('a package that the registry never serves stops the release', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { hiddenPolls: 1000 });
  const { dependencies, sleeps } = harness(registry);
  await assert.rejects(
    publish(settings(file, { waitSeconds: 20 }), dependencies),
    (error) => error instanceof PublishError && /does not serve/.test(error.message),
  );
  assert.equal(published(registry).length, 1);
  assert.equal(sleeps.length, 2);
});

test('a wait of zero seconds does not poll after publishing', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { hiddenPolls: 1000 });
  const { dependencies, sleeps } = harness(registry);
  await publish(settings(file, { waitSeconds: 0 }), dependencies);
  assert.equal(published(registry).length, 3);
  assert.equal(sleeps.length, 0);
  assert.equal(registry.calls.filter((call) => call.args[0] === 'view').length, 3);
});

test('a package that is already on the registry is skipped', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { published: ['@sysora/cli-linux-x64'] });
  const { dependencies, log } = harness(registry);
  await publish(settings(file), dependencies);
  assert.equal(published(registry).length, 2);
  assert.ok(log.some((line) => line.includes('@sysora/cli-linux-x64') && line.includes('skipping')));
});

test('publishing stops at the first failure', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { failOn: `@sysora/cli-linux-x64@${VERSION}` });
  const { dependencies } = harness(registry);
  await assert.rejects(publish(settings(file), dependencies), PublishError);
  assert.equal(published(registry).length, 1);
});

test('a dry run never asks the registry and never waits', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root);
  const { dependencies, sleeps } = harness(registry, {});
  await publish(settings(file, { dryRun: true, provenance: false }), dependencies);
  assert.equal(registry.calls.length, 3);
  assert.ok(registry.calls.every((call) => call.args.includes('--dry-run')));
  assert.equal(sleeps.length, 0);
});

test('provenance is refused outside GitHub Actions before anything is published', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root);
  const { dependencies } = harness(registry, {});
  await assert.rejects(
    publish(settings(file), dependencies),
    (error) => error instanceof PublishError && /GitHub Actions/.test(error.message),
  );
  assert.equal(registry.calls.length, 0);
});

test('a publication from a terminal omits provenance', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root);
  const { dependencies } = harness(registry, {});
  await publish(settings(file, { provenance: false }), dependencies);
  for (const call of published(registry)) {
    assert.ok(!call.args.includes('--provenance'));
  }
});

test('registry errors other than not found are not mistaken for an unpublished package', () => {
  const entry = { name: 'sysora', version: VERSION };
  const unreachable = () => ({ status: 1, stdout: '', stderr: 'npm error code ECONNREFUSED' });
  assert.throws(() => alreadyPublished(entry, unreachable), PublishError);
  assert.equal(
    alreadyPublished(entry, () => NOT_FOUND),
    false,
  );
  assert.equal(
    alreadyPublished(entry, () => ({ status: 0, stdout: '', stderr: '' })),
    false,
  );
  assert.throws(() => alreadyPublished(entry, () => ({ error: new Error('spawn npm ENOENT') })), PublishError);
});
