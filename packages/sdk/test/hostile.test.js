import assert from 'node:assert/strict';
import test from 'node:test';

import { Client, SdkError } from '../src/index.js';
import { hubOnUnix, json } from './support.js';

const OK = 'HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}';

function bytes(...parts) {
  return Buffer.concat(parts.map((part) => (typeof part === 'string' ? Buffer.from(part, 'latin1') : Buffer.from(part))));
}

const REFUSED = [
  ['a redirect', 'HTTP/1.1 302 Found\r\nLocation: http://192.0.2.1/\r\nContent-Length: 0\r\n\r\n', 'redirect'],
  ['a permanent redirect', 'HTTP/1.1 308 Permanent Redirect\r\nLocation: /v1/x\r\nContent-Length: 0\r\n\r\n', 'redirect'],
  ['an interim reply', `HTTP/1.1 100 Continue\r\n\r\n${OK}`, 'protocol'],
  ['a reply without a length', 'HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}', 'protocol'],
  ['two lengths', 'HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}', 'protocol'],
  ['a chunked body', 'HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n', 'protocol'],
  ['a compressed body', 'HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 2\r\n\r\n{}', 'protocol'],
  ['a folded header', 'HTTP/1.1 200 OK\r\nX-A: b\r\n c\r\nContent-Length: 2\r\n\r\n{}', 'protocol'],
  ['a header without a colon', 'HTTP/1.1 200 OK\r\nno colon here\r\nContent-Length: 2\r\n\r\n{}', 'protocol'],
  ['a header name that is not a token', 'HTTP/1.1 200 OK\r\nbad name: x\r\nContent-Length: 2\r\n\r\n{}', 'protocol'],
  ['a garbage status line', 'GARBAGE\r\n\r\n', 'protocol'],
  ['HTTP/2', 'HTTP/2 200 OK\r\nContent-Length: 2\r\n\r\n{}', 'protocol'],
  ['a two digit status', 'HTTP/1.1 20 OK\r\nContent-Length: 2\r\n\r\n{}', 'protocol'],
  ['a status that is not a number', 'HTTP/1.1 abc OK\r\nContent-Length: 2\r\n\r\n{}', 'protocol'],
  ['a negative length', 'HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n{}', 'protocol'],
  ['a length in hex', 'HTTP/1.1 200 OK\r\nContent-Length: 0x2\r\n\r\n{}', 'protocol'],
  ['a length in exponent form', 'HTTP/1.1 200 OK\r\nContent-Length: 1e3\r\n\r\n{}', 'protocol'],
  ['a length of twenty digits', 'HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999\r\n\r\n', 'protocol'],
  ['a length no memory could hold', 'HTTP/1.1 200 OK\r\nContent-Length: 9999999999999999999\r\n\r\n', 'too_large'],
  ['a length above the cap', 'HTTP/1.1 200 OK\r\nContent-Length: 20000000\r\n\r\n', 'too_large'],
  [
    'a head that is not text',
    bytes('HTTP/1.1 200 OK\r\nX-A: ', [0xff, 0xfe], '\r\nContent-Length: 2\r\n\r\n{}'),
    'protocol',
  ],
  ['too many headers', `HTTP/1.1 200 OK\r\n${'X-A: b\r\n'.repeat(101)}Content-Length: 2\r\n\r\n{}`, 'protocol'],
  ['a head over the limit', `HTTP/1.1 200 OK\r\nX-Pad: ${'a'.repeat(20000)}\r\nContent-Length: 2\r\n\r\n{}`, 'too_large'],
  ['a head that never ends', `HTTP/1.1 200 OK\r\n${'X-Pad: aaaaaaaa\r\n'.repeat(2000)}`, 'too_large'],
  ['a body shorter than its length', 'HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{}', 'protocol'],
  ['a head cut short', 'HTTP/1.1 200 OK\r\nContent-Len', 'protocol'],
  ['no reply at all', '', 'protocol'],
];

for (const [name, raw, code] of REFUSED) {
  test(`${name} is refused as ${code}`, async (t) => {
    const hub = await hubOnUnix(t, (request, connection) => {
      connection.end(raw);
    });
    const client = Client.unix(hub.socket, 'acme');
    await assert.rejects(client.hostsPage(), (error) => {
      assert.ok(error instanceof SdkError);
      assert.equal(error.code, code, error.message);
      return true;
    });
    assert.equal(hub.requests.length, 1);
  });
}

test('a redirect is never followed, so a second connection is never opened', async (t) => {
  const hub = await hubOnUnix(t, (request, connection) => {
    connection.end('HTTP/1.1 307 Temporary Redirect\r\nLocation: /v1/hosts?tenant=other\r\nContent-Length: 0\r\n\r\n');
  });
  await assert.rejects(Client.unix(hub.socket, 'acme').hosts(), { code: 'redirect', status: 307 });
  assert.equal(hub.connections, 1);
});

test('a body over the cap that the client was told to keep is refused from the head alone', async (t) => {
  const hub = await hubOnUnix(t, (request, connection) => {
    connection.write('HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n');
  });
  const client = Client.unix(hub.socket, 'acme', { limits: { maxBodyBytes: 10 } });
  const started = performance.now();
  await assert.rejects(client.status(), { code: 'too_large', limit: 10 });
  assert.ok(performance.now() - started < 2000);
});

test('bytes after the declared length are ignored, and an endless tail is not read', async (t) => {
  const tail = Buffer.alloc(4 * 1024 * 1024, 0x41);
  const hub = await hubOnUnix(t, (request, connection) => {
    connection.write('HTTP/1.1 200 OK\r\nContent-Length: 14\r\n\r\n{"tenants":[]}');
    connection.write(tail);
  });
  assert.deepEqual(await Client.unix(hub.socket, 'acme').tenants(), []);
});

test('a server that never answers is cut at the request deadline', async (t) => {
  const hub = await hubOnUnix(t, () => undefined);
  const client = Client.unix(hub.socket, 'acme', { limits: { requestTimeoutMs: 200 } });
  const started = performance.now();
  await assert.rejects(client.status(), { code: 'timeout', phase: 'request' });
  assert.ok(performance.now() - started < 2000);
});

test('a head sent one byte at a time cannot stretch the deadline', async (t) => {
  const hub = await hubOnUnix(t, (request, connection) => {
    const head = Buffer.from(`HTTP/1.1 200 OK\r\nX-Pad: ${'a'.repeat(5000)}\r\n`);
    let index = 0;
    const timer = setInterval(() => {
      if (connection.destroyed || index >= head.length) {
        clearInterval(timer);
        return;
      }
      connection.write(head.subarray(index, index + 1));
      index += 1;
    }, 10);
    connection.on('close', () => clearInterval(timer));
  });
  const client = Client.unix(hub.socket, 'acme', { limits: { requestTimeoutMs: 300 } });
  const started = performance.now();
  await assert.rejects(client.status(), { code: 'timeout', phase: 'request' });
  assert.ok(performance.now() - started < 2000);
});

test('a body sent one byte at a time cannot stretch the body deadline', async (t) => {
  const hub = await hubOnUnix(t, (request, connection) => {
    connection.write('HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n');
    const timer = setInterval(() => {
      if (connection.destroyed) {
        clearInterval(timer);
        return;
      }
      connection.write('{');
    }, 10);
    connection.on('close', () => clearInterval(timer));
  });
  const client = Client.unix(hub.socket, 'acme', { limits: { bodyTimeoutMs: 300 } });
  const started = performance.now();
  await assert.rejects(client.status(), { code: 'timeout', phase: 'body' });
  assert.ok(performance.now() - started < 2000);
});

test('a socket that is not there is a connect error, and one that is closed at once is a protocol error', async (t) => {
  await assert.rejects(Client.unix('/nonexistent/sysora.sock', 'acme').status(), { code: 'connect' });
  const hub = await hubOnUnix(t, (request, connection) => {
    connection.destroy();
  });
  await assert.rejects(Client.unix(hub.socket, 'acme').status(), (error) => {
    assert.ok(['protocol', 'io'].includes(error.code), error.code);
    return true;
  });
});

const MALFORMED = [
  ['text that is not JSON', 'nope', (client) => client.status()],
  ['a status that is a list', '[]', (client) => client.status()],
  ['a status that is null', 'null', (client) => client.status()],
  ['hosts that are not a list', '{"hosts":"x"}', (client) => client.hostsPage()],
  ['a host that is not an object', '{"hosts":[1]}', (client) => client.hostsPage()],
  ['a cursor that is not text', '{"hosts":[],"next":5}', (client) => client.hostsPage()],
  ['tenants that are not names', '{"tenants":[1]}', (client) => client.tenants()],
  ['incidents that are not a list', '{"incidents":{}}', (client) => client.incidentsPage()],
  ['a case file that is a list', '[]', (client) => client.caseFile('h', 'i')],
  ['a host status that is a number', '7', (client) => client.hostStatus('h')],
];

for (const [name, body, call] of MALFORMED) {
  test(`${name} is a JSON error`, async (t) => {
    const hub = await hubOnUnix(t, () => ({ status: 200, body }));
    await assert.rejects(call(Client.unix(hub.socket, 'acme')), { code: 'json' });
  });
}

test('a document nested a hundred thousand levels deep is an error and not a crash', async (t) => {
  const depth = 100_000;
  const body = `${'['.repeat(depth)}${']'.repeat(depth)}`;
  const hub = await hubOnUnix(t, () => ({ status: 200, body }));
  await assert.rejects(Client.unix(hub.socket, 'acme').status(), { code: 'json' });
});

test('a key called __proto__ in a reply does not reach the prototype of anything', async (t) => {
  const hub = await hubOnUnix(t, () => ({
    status: 200,
    body: '{"tenants":["a"],"__proto__":{"polluted":true},"constructor":{"prototype":{"polluted":true}}}',
  }));
  assert.deepEqual(await Client.unix(hub.socket, 'acme').tenants(), ['a']);
  assert.equal({}.polluted, undefined);
  assert.equal(Object.prototype.polluted, undefined);
});

test('a Hub that always names a next page cannot keep the client going past its item budget', async (t) => {
  let counter = 0;
  const hub = await hubOnUnix(t, () => {
    counter += 1;
    return json(200, { hosts: [{ host_id: `h${counter}a` }, { host_id: `h${counter}b` }], next: `c${counter}` });
  });
  const listing = await Client.unix(hub.socket, 'acme', { limits: { maxItems: 5 } }).hosts();
  assert.equal(listing.truncated, true);
  assert.equal(listing.items.length, 5);
  assert.equal(hub.requests.length, 3);
});

test('the error of a reply is cut and cleaned before it reaches the caller', async (t) => {
  const hub = await hubOnUnix(t, () =>
    json(500, { error: `\u001b]0;title\u0007${'y'.repeat(1000)}\r\nSet-Cookie: x=1` }),
  );
  await assert.rejects(Client.unix(hub.socket, 'acme').status(), (error) => {
    assert.equal(error.code, 'status');
    assert.ok(!/[\u0000-\u001f]/.test(error.hubMessage));
    assert.equal(Array.from(error.hubMessage).length, 200);
    assert.ok(!/[\u0000-\u001f]/.test(error.message));
    return true;
  });
});
