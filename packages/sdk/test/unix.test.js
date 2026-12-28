import assert from 'node:assert/strict';
import test from 'node:test';
import { inspect } from 'node:util';

import { Client, SdkError, caseDocument } from '../src/index.js';
import { hubOnUnix, json } from './support.js';

async function failure(promise) {
  try {
    await promise;
  } catch (error) {
    assert.ok(error instanceof SdkError, String(error));
    return error;
  }
  return assert.fail('the call did not fail');
}

test('status and tenants are plain GET requests that carry only the headers they need', async (t) => {
  const hub = await hubOnUnix(t, (request) =>
    request.target === '/v1/status'
      ? json(200, { version: '0.1.0', uptime_seconds: 5, connected_hosts: 1, tenants: 2 })
      : json(200, { tenants: ['acme', 'globex'] }),
  );
  const client = Client.unix(hub.socket, 'acme');
  assert.equal((await client.status()).connected_hosts, 1);
  assert.deepEqual(await client.tenants(), ['acme', 'globex']);
  assert.deepEqual(
    hub.requests.map((request) => request.line),
    ['GET /v1/status HTTP/1.1', 'GET /v1/tenants HTTP/1.1'],
  );
  for (const request of hub.requests) {
    assert.deepEqual([...request.headers.keys()].sort(), ['accept', 'connection', 'host']);
    assert.equal(request.headers.get('connection'), 'close');
  }
});

test('every route carries the tenant, the page size and encoded parameters', async (t) => {
  const hub = await hubOnUnix(t, (request) => {
    if (request.target.startsWith('/v1/hosts/status')) {
      return json(200, { host_id: 'h-1', status: { ticks: 1 } });
    }
    if (request.target.startsWith('/v1/hosts')) {
      return json(200, { hosts: [{ host_id: 'h-1' }], next: null });
    }
    if (request.target.startsWith('/v1/cases')) {
      return json(200, { host_id: 'h-1', id: 'memory-1', content_type: 'application/json', content: {} });
    }
    return json(200, { incidents: [{ host_id: 'h-1', id: 'memory-1', state: 'open' }], next: null });
  });
  const client = Client.unix(hub.socket, 'acme');
  await client.hostsPage();
  await client.hostsPage('a b&c');
  await client.host('h-1');
  await client.hostStatus('h-1');
  await client.incidentsPage({ host: 'h 1', openOnly: true }, 'cur.1.2');
  await client.incidentsPage();
  await client.incident('h-1', 'memory-1');
  await client.caseFile('h-1', 'memory-1');
  assert.deepEqual(
    hub.requests.map((request) => request.target),
    [
      '/v1/hosts?tenant=acme&limit=100',
      '/v1/hosts?tenant=acme&limit=100&after=a%20b%26c',
      '/v1/hosts?tenant=acme&host=h-1&limit=1',
      '/v1/hosts/status?tenant=acme&host=h-1',
      '/v1/incidents?tenant=acme&open=true&host=h%201&limit=100&before=cur.1.2',
      '/v1/incidents?tenant=acme&limit=100',
      '/v1/incidents?tenant=acme&host=h-1&id=memory-1&limit=1',
      '/v1/cases?tenant=acme&host=h-1&id=memory-1',
    ],
  );
  assert.ok(hub.requests.every((request) => request.method === 'GET'));
});

test('an id cannot forge a request: it is encoded, so the Hub sees one request line', async (t) => {
  const hub = await hubOnUnix(t, () => json(200, { hosts: [], next: null }));
  const client = Client.unix(hub.socket, 'acme');
  await client.host('h\r\nX-Forged: yes\r\n\r\nGET /v1/hosts HTTP/1.1');
  assert.equal(hub.requests.length, 1);
  assert.equal(hub.requests[0].headers.has('x-forged'), false);
  assert.ok(hub.requests[0].target.includes('%0D%0AX-Forged%3A%20yes'), hub.requests[0].target);
  assert.equal(hub.requests[0].line.split(' ').length, 3);
});

test('input the client will not send is refused before any connection is made', async (t) => {
  const hub = await hubOnUnix(t, () => json(200, {}));
  for (const tenant of ['', 'a b', 'a/b', 'é', 'x'.repeat(65), undefined, 7]) {
    assert.throws(() => Client.unix(hub.socket, tenant), { code: 'config' }, String(tenant));
  }
  assert.throws(() => Client.unix('', 'acme'), { code: 'config' });
  const client = Client.unix(hub.socket, 'acme');
  const tooLong = 'x'.repeat(129);
  for (const call of [
    () => client.hostsPage(''),
    () => client.hostsPage(tooLong),
    () => client.host(''),
    () => client.host(tooLong),
    () => client.hostStatus(''),
    () => client.incident('', 'x'),
    () => client.incident('x', tooLong),
    () => client.caseFile('x', ''),
    () => client.incidentsPage({ host: '' }),
    () => client.incidentsPage({ openOnly: 'yes' }),
    () => client.incidentsPage({ unknown: true }),
    () => client.incidentsPage({}, ''),
    () => client.incidentsPage({}, 'c'.repeat(1025)),
    () => client.follow({}, 'tomorrow'),
    () => client.follow({}, { cursor: '' }),
  ]) {
    const error = await failure(Promise.resolve().then(call));
    assert.match(error.code, /^(config|protocol)$/);
  }
  assert.equal(hub.connections, 0);
});

test('hosts follows the cursors to the end, and stops with truncated at the item budget', async (t) => {
  const pages = new Map([
    [null, { hosts: [{ host_id: 'a' }, { host_id: 'b' }], next: 'b' }],
    ['b', { hosts: [{ host_id: 'c' }, { host_id: 'd' }], next: 'd' }],
    ['d', { hosts: [{ host_id: 'e' }], next: null }],
  ]);
  const hub = await hubOnUnix(t, (request) => {
    const after = new URL(request.target, 'http://hub').searchParams.get('after');
    return json(200, pages.get(after));
  });
  const whole = await Client.unix(hub.socket, 'acme').hosts();
  assert.deepEqual(whole.items.map((host) => host.host_id), ['a', 'b', 'c', 'd', 'e']);
  assert.equal(whole.truncated, false);
  const cut = await Client.unix(hub.socket, 'acme', { limits: { maxItems: 3 } }).hosts();
  assert.deepEqual(cut.items.map((host) => host.host_id), ['a', 'b', 'c']);
  assert.equal(cut.truncated, true);
});

test('incidents follows the cursors the same way and keeps the filters on every page', async (t) => {
  const hub = await hubOnUnix(t, (request) => {
    const before = new URL(request.target, 'http://hub').searchParams.get('before');
    return before === null
      ? json(200, { incidents: [{ host_id: 'h', id: 'i1' }], next: '5.68.69' })
      : json(200, { incidents: [{ host_id: 'h', id: 'i2' }], next: null });
  });
  const listing = await Client.unix(hub.socket, 'acme').incidents({ host: 'h', openOnly: true });
  assert.deepEqual(listing.items.map((item) => item.id), ['i1', 'i2']);
  assert.equal(listing.truncated, false);
  for (const request of hub.requests) {
    assert.match(request.target, /open=true&host=h&limit=100/);
  }
});

test('a cursor that is empty, repeated, too long or attached to an empty page is a protocol error', async (t) => {
  const replies = {
    empty: { hosts: [{ host_id: 'a' }], next: '' },
    repeated: { hosts: [{ host_id: 'a' }], next: 'a' },
    long: { hosts: [{ host_id: 'a' }], next: 'x'.repeat(129) },
    nothing: { hosts: [], next: 'a' },
  };
  for (const [name, reply] of Object.entries(replies)) {
    const hub = await hubOnUnix(t, () => json(200, reply));
    const client = Client.unix(hub.socket, 'acme');
    const error = await failure(client.hosts());
    assert.equal(error.code, 'protocol', name);
  }
  const loop = await hubOnUnix(t, () => json(200, { hosts: [{ host_id: 'a' }], next: 'a' }));
  const error = await failure(Client.unix(loop.socket, 'acme').hosts());
  assert.equal(error.code, 'protocol');
  assert.ok(loop.requests.length <= 2, String(loop.requests.length));
});

test('a missing record is null, and a refusal of the Hub is typed and cleaned', async (t) => {
  const hub = await hubOnUnix(t, (request) => {
    if (request.target.startsWith('/v1/hosts/status')) {
      return json(404, { error: 'no status' });
    }
    if (request.target.startsWith('/v1/cases')) {
      return json(404, { error: 'no case' });
    }
    if (request.target.startsWith('/v1/tenants')) {
      return json(403, { error: 'not your tenant\u001b[31m' });
    }
    if (request.target.startsWith('/v1/incidents')) {
      return json(500, { error: `bad\u0000${'x'.repeat(500)}` });
    }
    return json(404, { error: 'no such route' });
  });
  const client = Client.unix(hub.socket, 'acme');
  assert.equal(await client.hostStatus('h-1'), null);
  assert.equal(await client.caseFile('h-1', 'memory-1'), null);
  const forbidden = await failure(client.tenants());
  assert.equal(forbidden.code, 'forbidden');
  assert.equal(forbidden.status, 403);
  assert.equal(forbidden.hubMessage, 'not your tenant[31m');
  const broken = await failure(client.incidents());
  assert.equal(broken.code, 'status');
  assert.equal(broken.status, 500);
  assert.equal(Array.from(broken.hubMessage).length, 200);
  assert.ok(!broken.hubMessage.includes('\u0000'));
  const unknown = await failure(client.status());
  assert.equal(unknown.code, 'status');
  assert.equal(unknown.status, 404);
});

test('a case document is read from an object or from text and from nothing else', () => {
  assert.deepEqual(caseDocument({ content: { schema: 1 } }), { schema: 1 });
  assert.deepEqual(caseDocument({ content: '{"schema":1}' }), { schema: 1 });
  for (const content of ['not json', '[1]', '7', null, 7, [1], undefined]) {
    assert.equal(caseDocument({ content }), null);
  }
  assert.equal(caseDocument(null), null);
});

test('the text of a client never carries a credential', async (t) => {
  const hub = await hubOnUnix(t, () => json(200, {}));
  const client = Client.unix(hub.socket, 'acme');
  for (const text of [JSON.stringify(client), inspect(client), String(client.target.socket)]) {
    assert.ok(text.includes('acme') || text.includes('hub.sock'), text);
    assert.ok(!/PRIVATE|BEGIN/.test(text), text);
  }
  assert.equal(client.tenant, 'acme');
  assert.equal(client.credentialTenant, null);
  assert.equal(client.withTenant('globex').tenant, 'globex');
  assert.equal(client.withLimits({ pageSize: 10 }).limits.pageSize, 10);
  assert.equal(client.limits.pageSize, 100);
});

test('follow reads the feed from the head, keeps its cursor, waits its interval and stops on abort', async (t) => {
  const hub = await hubOnUnix(t, (request) => {
    const since = new URL(request.target, 'http://hub').searchParams.get('since');
    if (since === 'head') {
      return json(200, { incidents: [], next: '10.68.61' });
    }
    return json(200, { incidents: [{ host_id: 'h', id: 'i1' }], next: '20.68.69' });
  });
  const client = Client.unix(hub.socket, 'acme', { limits: { followIntervalMs: 500 } });
  const follower = client.follow({ host: 'h' }, 'head');
  assert.equal(follower.cursor, 'head');
  assert.equal(follower.intervalMs, 500);
  assert.deepEqual(await follower.poll(), []);
  assert.equal(follower.cursor, '10.68.61');
  const started = performance.now();
  const second = await follower.poll();
  assert.ok(performance.now() - started >= 450, 'the second poll waited for the interval');
  assert.deepEqual(second.map((item) => item.id), ['i1']);
  assert.equal(follower.cursor, '20.68.69');
  assert.equal(hub.requests.length, 2);
  assert.match(hub.requests[0].target, /host=h&limit=100&since=head$/);
  assert.match(hub.requests[1].target, /since=10\.68\.61$/);
  const stop = new AbortController();
  const pending = follower.poll({ signal: stop.signal });
  stop.abort();
  assert.equal(await pending, null);
  assert.equal(await follower.poll({ signal: stop.signal }), null);
  assert.equal(hub.requests.length, 2);
});

test('follow continues at once while pages are full, and refuses a feed with no cursor', async (t) => {
  let served = 0;
  const hub = await hubOnUnix(t, () => {
    served += 1;
    if (served === 1) {
      return json(200, { incidents: [{ host_id: 'h', id: 'a' }, { host_id: 'h', id: 'b' }], next: '1.68.61' });
    }
    if (served === 2) {
      return json(200, { incidents: [{ host_id: 'h', id: 'c' }], next: '2.68.63' });
    }
    return json(200, { incidents: [] });
  });
  const client = Client.unix(hub.socket, 'acme', { limits: { pageSize: 2 } });
  const follower = client.follow({}, 'beginning');
  assert.equal(follower.cursor, '0..');
  const batch = await follower.poll();
  assert.deepEqual(batch.map((item) => item.id), ['a', 'b', 'c']);
  assert.equal(follower.cursor, '2.68.63');
  const error = await failure(client.follow({}, { cursor: '2.68.63' }).poll());
  assert.equal(error.code, 'protocol');
  const stream = client.follow({}, { cursor: '2.68.63' });
  assert.equal(stream.cursor, '2.68.63');
});

test('changes yields only the batches that hold something and ends on abort', async (t) => {
  let served = 0;
  const hub = await hubOnUnix(t, () => {
    served += 1;
    return json(200, {
      incidents: served === 2 ? [{ host_id: 'h', id: 'x' }] : [],
      next: `${served}.68.61`,
    });
  });
  const client = Client.unix(hub.socket, 'acme', { limits: { followIntervalMs: 500 } });
  const stop = new AbortController();
  const seen = [];
  for await (const batch of client.follow({}, 'head').changes({ signal: stop.signal })) {
    seen.push(batch.map((item) => item.id));
    stop.abort();
  }
  assert.deepEqual(seen, [['x']]);
});
