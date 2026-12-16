'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const { PLATFORMS } = require('../sysora/lib/platform');
const { sha256 } = require('../scripts/lib/digest');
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
const FOUND = { status: 0, stdout: `${VERSION}\n`, stderr: '' };
const NOT_FOUND = { status: 1, stdout: '', stderr: 'npm error code E404\nnpm error 404 Not Found' };
const UNREACHABLE = { status: 1, stdout: '', stderr: 'npm error code ECONNREFUSED' };
const BINARY = Buffer.from('the bytes of a binary');
const LAUNCHER = 'sysora';
const PACKAGES = [...Object.values(PLATFORMS).map((entry) => entry.packageName), LAUNCHER].map(
  (name) => ({ name, directory: path.join('packages', name.replace('@sysora/', '')) }),
);
const FIRST = PACKAGES[0].name;

function tempDirectory(t) {
  const directory = fs.realpathSync(makeTempDir());
  t.after(() => removeDir(directory));
  return directory;
}

function stage(root, entry, { version = VERSION, binary = BINARY } = {}) {
  const directory = path.join(root, entry.directory);
  fs.mkdirSync(directory, { recursive: true });
  fs.writeFileSync(
    path.join(directory, 'package.json'),
    JSON.stringify({ name: entry.name, version }),
  );
  if (entry.name !== LAUNCHER) {
    fs.mkdirSync(path.join(directory, 'bin'), { recursive: true });
    fs.writeFileSync(path.join(directory, 'bin', 'sysora'), binary);
  }
  return directory;
}

function recorded(entry) {
  const base = { ...entry, version: VERSION };
  return entry.name === LAUNCHER ? base : { ...base, binarySha256: sha256(BINARY) };
}

function writeManifest(t, overrides = {}) {
  const root = tempDirectory(t);
  for (const entry of PACKAGES) {
    stage(root, entry);
  }
  const manifest = { version: VERSION, packages: PACKAGES.map(recorded), ...overrides };
  const file = path.join(root, 'npm-manifest.json');
  fs.writeFileSync(file, JSON.stringify(manifest));
  return { root, file };
}

function rewriteManifest(file, mutate) {
  const manifest = JSON.parse(fs.readFileSync(file, 'utf8'));
  mutate(manifest);
  fs.writeFileSync(file, JSON.stringify(manifest));
}

function entryOf(manifest, name) {
  return manifest.packages.find((entry) => entry.name === name);
}

function fakeRegistry(root, options = {}) {
  const {
    published = [],
    hiddenPolls = 0,
    unreachablePolls = 0,
    failOn = null,
    failure = { status: 1 },
    clock = null,
    pollCost = 0,
  } = options;
  const specs = new Map(
    PACKAGES.map((entry) => [path.join(root, entry.directory), `${entry.name}@${VERSION}`]),
  );
  const visible = new Set(published.map((name) => `${name}@${VERSION}`));
  const hidden = new Map();
  const unreachable = new Map();
  const calls = [];
  const view = (spec) => {
    if (clock) {
      clock.milliseconds += pollCost;
    }
    if (unreachable.get(spec) > 0) {
      unreachable.set(spec, unreachable.get(spec) - 1);
      return UNREACHABLE;
    }
    if (hidden.get(spec) > 0) {
      hidden.set(spec, hidden.get(spec) - 1);
      return NOT_FOUND;
    }
    if (hidden.has(spec)) {
      hidden.delete(spec);
      visible.add(spec);
    }
    return visible.has(spec) ? FOUND : NOT_FOUND;
  };
  const run = (command, args) => {
    calls.push({ command, args });
    if (args[0] === 'view') {
      return view(args[2]);
    }
    const spec = specs.get(args[1]);
    if (spec === failOn) {
      return failure;
    }
    hidden.set(spec, hiddenPolls);
    unreachable.set(spec, unreachablePolls);
    return { status: 0 };
  };
  return { calls, run };
}

function settings(file, overrides = {}) {
  return { manifest: file, dryRun: false, provenance: true, waitSeconds: 900, ...overrides };
}

function harness(registry, environment = ACTIONS, clock = { milliseconds: 0 }) {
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
        clock.milliseconds += milliseconds;
      },
      now: () => clock.milliseconds,
      environment,
    },
  };
}

function published(registry) {
  return registry.calls.filter((call) => call.args[0] === 'publish');
}

function refusal(pattern) {
  return (error) => error instanceof PublishError && pattern.test(error.message);
}

async function assertRefused(t, tamper, pattern, options = {}) {
  const { root, file } = writeManifest(t);
  tamper({ root, file });
  const registry = fakeRegistry(root);
  const { dependencies } = harness(registry, options.environment);
  await assert.rejects(
    publish(settings(file, options.settings), dependencies),
    refusal(pattern),
  );
  assert.equal(registry.calls.length, 0);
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

test('versions with build metadata or leading zeros are not valid', () => {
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
    waitSeconds: 900,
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

test('a manifest written by the build is accepted', (t) => {
  const { file } = writeManifest(t);
  const manifest = readManifest(file);
  assert.equal(manifest.version, VERSION);
  assert.deepEqual(
    manifest.packages.map((entry) => entry.name),
    PACKAGES.map((entry) => entry.name),
  );
});

test('a manifest that is missing or not JSON is refused', (t) => {
  const root = tempDirectory(t);
  assert.throws(() => readManifest(path.join(root, 'absent.json')), refusal(/cannot read/));
  const garbage = path.join(root, 'garbage.json');
  fs.writeFileSync(garbage, 'not json');
  assert.throws(() => readManifest(garbage), refusal(/cannot read/));
});

test('a manifest whose packages disagree on the version is refused', (t) => {
  const { file } = writeManifest(t);
  rewriteManifest(file, (manifest) => {
    entryOf(manifest, LAUNCHER).version = '9.9.9';
  });
  assert.throws(() => readManifest(file), refusal(/does not match/));
});

test('a manifest without a valid version or without packages is refused', (t) => {
  const { file } = writeManifest(t, { version: 'latest' });
  assert.throws(() => readManifest(file), refusal(/not a package manifest/));
  const empty = writeManifest(t, { packages: [] });
  assert.throws(() => readManifest(empty.file), refusal(/not a package manifest/));
});

test('a manifest that lists a package of another project is refused', (t) => {
  const { file } = writeManifest(t);
  rewriteManifest(file, (manifest) => {
    manifest.packages[0].name = 'left-pad';
  });
  assert.throws(() => readManifest(file), refusal(/not a package of this project/));
});

test('a manifest that lists a package twice or leaves one out is refused', (t) => {
  const twice = writeManifest(t);
  rewriteManifest(twice.file, (manifest) => {
    manifest.packages.unshift({ ...manifest.packages[0] });
  });
  assert.throws(() => readManifest(twice.file), refusal(/listed twice/));
  const missing = writeManifest(t);
  rewriteManifest(missing.file, (manifest) => {
    manifest.packages = manifest.packages.filter((entry) => entry.name !== FIRST);
  });
  assert.throws(() => readManifest(missing.file), refusal(/does not list/));
});

test('a manifest must list the launcher after the packages it depends on', (t) => {
  const { file } = writeManifest(t);
  rewriteManifest(file, (manifest) => {
    manifest.packages.reverse();
  });
  assert.throws(() => readManifest(file), refusal(/after the platform packages/));
});

test('a manifest entry without a directory is refused', (t) => {
  const { file } = writeManifest(t);
  rewriteManifest(file, (manifest) => {
    delete manifest.packages[0].directory;
  });
  assert.throws(() => readManifest(file), refusal(/without a directory/));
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

test('the registry is asked for fresh data', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root);
  const { dependencies } = harness(registry);
  await publish(settings(file), dependencies);
  const view = registry.calls.find((call) => call.args[0] === 'view');
  assert.deepEqual(view.args, ['view', '--prefer-online', `${FIRST}@${VERSION}`, 'version']);
});

test('each package is served by the registry before the next one is published', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { hiddenPolls: 2 });
  const { dependencies, sleeps, log } = harness(registry);
  await publish(settings(file), dependencies);
  const events = registry.calls.map((call) =>
    call.args[0] === 'publish' ? `publish ${path.basename(call.args[1])}` : `view ${call.args[2]}`,
  );
  const launcherPublish = events.indexOf(`publish ${LAUNCHER}`);
  const platformViews = events
    .slice(0, launcherPublish)
    .filter((event) => event === `view ${PACKAGES[1].name}@${VERSION}`);
  assert.ok(platformViews.length >= 3, events.join('\n'));
  assert.equal(sleeps.length, 2 * PACKAGES.length);
  assert.ok(sleeps.every((milliseconds) => milliseconds === 10000));
  assert.equal(log.filter((line) => line.endsWith('is available')).length, PACKAGES.length);
});

test('a package that the registry never serves stops the release', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { hiddenPolls: 1000 });
  const { dependencies, sleeps } = harness(registry);
  await assert.rejects(
    publish(settings(file, { waitSeconds: 20 }), dependencies),
    refusal(/does not serve it after 20 seconds/),
  );
  assert.equal(published(registry).length, 1);
  assert.equal(sleeps.length, 2);
});

test('the wait is a time budget that polling itself consumes', async (t) => {
  const { root, file } = writeManifest(t);
  const clock = { milliseconds: 0 };
  const registry = fakeRegistry(root, { hiddenPolls: 1000, clock, pollCost: 4000 });
  const { dependencies, sleeps } = harness(registry, ACTIONS, clock);
  await assert.rejects(
    publish(settings(file, { waitSeconds: 20 }), dependencies),
    refusal(/does not serve it/),
  );
  assert.deepEqual(sleeps, [10000, 2000]);
});

test('registry errors while polling are retried within the budget', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { unreachablePolls: 2 });
  const { dependencies, sleeps, log } = harness(registry);
  await publish(settings(file), dependencies);
  assert.equal(published(registry).length, PACKAGES.length);
  assert.equal(sleeps.length, 2 * PACKAGES.length);
  assert.equal(log.filter((line) => line.endsWith('is available')).length, PACKAGES.length);
});

test('the last registry error is reported when the package never appears', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { unreachablePolls: 1000 });
  const { dependencies } = harness(registry);
  await assert.rejects(
    publish(settings(file, { waitSeconds: 20 }), dependencies),
    refusal(/the last query failed: .*ECONNREFUSED/),
  );
  assert.equal(published(registry).length, 1);
});

test('a registry error before publishing stops the release', async (t) => {
  const { file } = writeManifest(t);
  const calls = [];
  const run = (command, args) => {
    calls.push({ command, args });
    return UNREACHABLE;
  };
  const { dependencies } = harness({ run });
  await assert.rejects(publish(settings(file), dependencies), refusal(/ECONNREFUSED/));
  assert.equal(calls.length, 1);
});

test('a wait of zero seconds does not poll after publishing', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { hiddenPolls: 1000 });
  const { dependencies, sleeps } = harness(registry);
  await publish(settings(file, { waitSeconds: 0 }), dependencies);
  assert.equal(published(registry).length, PACKAGES.length);
  assert.equal(sleeps.length, 0);
  assert.equal(
    registry.calls.filter((call) => call.args[0] === 'view').length,
    PACKAGES.length,
  );
});

test('a package that is already on the registry is skipped', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { published: [FIRST] });
  const { dependencies, log } = harness(registry);
  await publish(settings(file), dependencies);
  assert.equal(published(registry).length, PACKAGES.length - 1);
  assert.ok(log.some((line) => line.includes(FIRST) && line.includes('skipping')));
});

test('publishing stops at the first failure and says why', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, { failOn: `${FIRST}@${VERSION}` });
  const { dependencies } = harness(registry);
  await assert.rejects(
    publish(settings(file), dependencies),
    refusal(/publishing .* failed: npm exited with status 1/),
  );
  assert.equal(published(registry).length, 1);
});

test('a publish that cannot start keeps the cause', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root, {
    failOn: `${FIRST}@${VERSION}`,
    failure: { error: new Error('spawn npm ENOENT') },
  });
  const { dependencies } = harness(registry);
  await assert.rejects(publish(settings(file), dependencies), refusal(/spawn npm ENOENT/));
});

test('a dry run never asks the registry and never waits', async (t) => {
  const { root, file } = writeManifest(t);
  const registry = fakeRegistry(root);
  const { dependencies, sleeps } = harness(registry, {});
  await publish(settings(file, { dryRun: true, provenance: false }), dependencies);
  assert.equal(registry.calls.length, PACKAGES.length);
  assert.ok(registry.calls.every((call) => call.args.includes('--dry-run')));
  assert.equal(sleeps.length, 0);
});

test('provenance is refused outside GitHub Actions before anything is published', async (t) => {
  await assertRefused(t, () => {}, /GitHub Actions/, { environment: {} });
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

test('a package that is not where the manifest says is refused', async (t) => {
  await assertRefused(
    t,
    ({ file }) => {
      rewriteManifest(file, (manifest) => {
        entryOf(manifest, LAUNCHER).directory = 'packages/absent';
      });
    },
    /is not staged at packages\/absent/,
  );
});

test('a package staged outside the directory of the manifest is refused', async (t) => {
  await assertRefused(
    t,
    ({ root, file }) => {
      const outside = tempDirectory(t);
      stage(outside, { name: LAUNCHER, directory: '.' });
      rewriteManifest(file, (manifest) => {
        entryOf(manifest, LAUNCHER).directory = path.relative(root, outside);
      });
    },
    /not inside the directory of the manifest/,
  );
});

test('a package reached through a link out of the directory is refused', async (t) => {
  await assertRefused(
    t,
    ({ root, file }) => {
      const outside = tempDirectory(t);
      stage(outside, { name: LAUNCHER, directory: '.' });
      fs.symlinkSync(outside, path.join(root, 'packages', 'linked'));
      rewriteManifest(file, (manifest) => {
        entryOf(manifest, LAUNCHER).directory = path.join('packages', 'linked');
      });
    },
    /not inside the directory of the manifest/,
  );
});

test('the directory of the manifest itself is not a package', async (t) => {
  await assertRefused(
    t,
    ({ file }) => {
      rewriteManifest(file, (manifest) => {
        entryOf(manifest, LAUNCHER).directory = '.';
      });
    },
    /not inside the directory of the manifest/,
  );
});

test('a staged package that is not the one the manifest lists is refused', async (t) => {
  await assertRefused(
    t,
    ({ root }) => {
      stage(root, PACKAGES.at(-1), { version: '9.9.9' });
    },
    /holds sysora@9\.9\.9, but the manifest lists sysora@/,
  );
  await assertRefused(
    t,
    ({ root }) => {
      const first = PACKAGES[0];
      fs.writeFileSync(
        path.join(root, first.directory, 'package.json'),
        JSON.stringify({ name: 'something-else', version: VERSION }),
      );
    },
    /holds something-else@/,
  );
});

test('a binary that differs from the staged one is refused', async (t) => {
  await assertRefused(
    t,
    ({ root }) => {
      stage(root, PACKAGES[0], { binary: Buffer.from('another binary') });
    },
    /digest differs from the manifest/,
  );
});

test('a platform package without its binary is refused', async (t) => {
  await assertRefused(
    t,
    ({ root }) => {
      fs.rmSync(path.join(root, PACKAGES[0].directory, 'bin', 'sysora'));
    },
    /has no binary at/,
  );
});

test('a binary that is a link is refused', async (t) => {
  await assertRefused(
    t,
    ({ root }) => {
      const binary = path.join(root, PACKAGES[0].directory, 'bin', 'sysora');
      const target = path.join(root, 'elsewhere');
      fs.writeFileSync(target, BINARY);
      fs.rmSync(binary);
      fs.symlinkSync(target, binary);
    },
    /not a regular file/,
  );
});

test('a platform package without a recorded digest is refused', async (t) => {
  await assertRefused(
    t,
    ({ file }) => {
      rewriteManifest(file, (manifest) => {
        delete manifest.packages[0].binarySha256;
      });
    },
    /records no digest/,
  );
});

test('a dry run checks the staged packages as well', async (t) => {
  await assertRefused(
    t,
    ({ root }) => {
      stage(root, PACKAGES[0], { binary: Buffer.from('another binary') });
    },
    /digest differs from the manifest/,
    { settings: { dryRun: true, provenance: false }, environment: {} },
  );
});

test('registry errors other than not found are not mistaken for an unpublished package', () => {
  const entry = { name: LAUNCHER, version: VERSION };
  assert.throws(() => alreadyPublished(entry, () => UNREACHABLE), PublishError);
  assert.equal(
    alreadyPublished(entry, () => NOT_FOUND),
    false,
  );
  assert.equal(
    alreadyPublished(entry, () => ({ status: 0, stdout: '', stderr: '' })),
    false,
  );
  assert.throws(
    () => alreadyPublished(entry, () => ({ error: new Error('spawn npm ENOENT') })),
    PublishError,
  );
});

test('a model file that differs from the staged one is refused', async (t) => {
  await assertRefused(
    t,
    ({ root, file }) => {
      const directory = path.join(root, PACKAGES[0].directory);
      const model = path.join(directory, 'share', 'sysora', 'models', 'manifest.toml');
      fs.mkdirSync(path.dirname(model), { recursive: true });
      fs.writeFileSync(model, 'changed\n');
      rewriteManifest(file, (manifest) => {
        entryOf(manifest, FIRST).models = [
          { path: 'share/sysora/models/manifest.toml', sha256: sha256(Buffer.from('original\n')) },
        ];
      });
    },
    /is not the one that was staged/,
  );
});

test('a model file outside its package is refused', async (t) => {
  await assertRefused(
    t,
    ({ file }) => {
      rewriteManifest(file, (manifest) => {
        entryOf(manifest, FIRST).models = [{ path: '../../npm-manifest.json', sha256: 'x' }];
      });
    },
    /outside its package/,
  );
});
