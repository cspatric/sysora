import assert from 'node:assert/strict';
import net from 'node:net';
import test from 'node:test';
import tls from 'node:tls';
import { inspect } from 'node:util';

import { X509Certificate } from 'node:crypto';

import { Client, SdkError, parseIdentity } from '../src/index.js';
import { credentialsOf } from '../src/identity.js';
import { verifyPeer } from '../src/pin.js';
import {
  certificates,
  hubOnTls,
  identityFile,
  identityText,
  json,
  opensslMissing,
} from './support.js';

const skip = opensslMissing;

const hostsReply = () => json(200, { hosts: [{ host_id: 'h-1', name: 'node-1' }], next: null });

async function operatorClient(certs, hub, serverName = 'localhost', options = {}, identityOptions = {}) {
  return Client.remoteFromFile(hub.address, serverName, identityFile(certs, identityOptions), options);
}

test('an operator reads over mutual TLS 1.3, and the Hub sees the certificate of the identity', { skip }, async (t) => {
  const certs = certificates(t);
  const hub = await hubOnTls(t, certs, hostsReply);
  const client = await operatorClient(certs, hub);
  assert.equal(client.tenant, null);
  assert.equal(client.credentialTenant, 'acme');
  assert.equal(client.target.kind, 'remote');
  assert.equal(client.target.hubPin, certs.hub.pin);
  const page = await client.hostsPage();
  assert.equal(page.hosts[0].host_id, 'h-1');
  await client.withTenant('acme').hostsPage();
  assert.deepEqual(
    hub.requests.map((request) => request.target),
    ['/v1/hosts?limit=100', '/v1/hosts?tenant=acme&limit=100'],
  );
  assert.equal(hub.requests[0].headers.get('host'), 'localhost');
  assert.deepEqual(hub.peers[0], {
    authorized: true,
    commonName: 'op_test',
    alpn: 'http/1.1',
    protocol: 'TLSv1.3',
  });
});

test('the text of a remote client and of its identity never carries the key or the certificate', { skip }, async (t) => {
  const certs = certificates(t);
  const hub = await hubOnTls(t, certs, hostsReply);
  const client = await operatorClient(certs, hub);
  const identity = parseIdentity(identityText(certs));
  const secrets = [certs.operator.keyPem, certs.operator.certPem];
  for (const text of [JSON.stringify(client), inspect(client), JSON.stringify(identity), inspect(identity), String(identity)]) {
    assert.ok(!/PRIVATE|BEGIN|MIG|MII/.test(text), text);
    for (const secret of secrets) {
      assert.ok(!text.includes(secret.split('\n')[1]), text);
    }
  }
  assert.ok(JSON.stringify(client).includes(certs.hub.pin));
  assert.equal(Object.isFrozen(identity), true);
  assert.throws(() => credentialsOf({}), { code: 'config' });
});

test('the Hub can be named by an IP address that its certificate lists', { skip }, async (t) => {
  const certs = certificates(t);
  const hub = await hubOnTls(t, certs, hostsReply);
  const client = await operatorClient(certs, hub, '127.0.0.1');
  assert.equal((await client.hostsPage()).hosts.length, 1);
});

const IMPOSTORS = [
  ['a certificate chain of another authority than the pinned one', 'forged', 'localhost', 'matches the pin', {}],
  ['a forged certificate that arrives with the pinned authority attached', 'attached', 'localhost', 'matches the pin', {}],
  [
    'a server that sends no authority at all',
    'bare',
    'localhost',
    'matches the pin',
    { ca: undefined, requestCert: false, rejectUnauthorized: false },
  ],
  ['a certificate for another name', 'elsewhere', 'localhost', 'server name', {}],
  ['a certificate that is not for a server', 'clientOnly', 'localhost', 'not for a server', {}],
  ['the right certificate asked for under another name', 'server', 'elsewhere.example', 'server name', {}],
];

for (const [name, which, serverName, reason, serverOptions] of IMPOSTORS) {
  test(`${name} is refused before one byte of a request is written`, { skip }, async (t) => {
    const certs = certificates(t);
    const presented = {
      forged: certs.forged,
      attached: { keyPem: certs.forged.keyPem, chainPem: certs.forged.certPem + certs.hub.certPem },
      bare: { keyPem: certs.server.keyPem, chainPem: certs.server.certPem },
      elsewhere: certs.elsewhere,
      clientOnly: certs.clientOnly,
      server: certs.server,
    }[which];
    const hub = await hubOnTls(t, certs, hostsReply, presented, serverOptions);
    const client = await operatorClient(certs, hub, serverName);
    await assert.rejects(client.hostsPage(), (error) => {
      assert.ok(error instanceof SdkError);
      assert.equal(error.code, 'transport', error.message);
      assert.ok(error.message.includes(reason), error.message);
      return true;
    });
    await new Promise((resolve) => setTimeout(resolve, 50));
    assert.equal(hub.bytes, 0);
    assert.equal(hub.requests.length, 0);
  });
}

test('a leaf that is not signed by the pinned authority is refused even when the chain names it', { skip }, (t) => {
  const certs = certificates(t);
  const der = (pem) => new X509Certificate(pem).raw;
  const anchor = { raw: der(certs.hub.certPem) };
  anchor.issuerCertificate = anchor;
  const names = { subjectaltname: 'DNS:localhost, IP Address:127.0.0.1', subject: { CN: 'localhost' } };
  const options = { serverName: 'localhost', pin: certs.hub.pin };
  const forged = { ...names, raw: der(certs.forged.certPem), issuerCertificate: anchor };
  assert.throws(
    () => verifyPeer({ getPeerCertificate: () => forged }, options, Date.now()),
    /not issued by the pinned certificate/,
  );
  const genuine = { ...names, raw: der(certs.server.certPem), issuerCertificate: anchor };
  verifyPeer({ getPeerCertificate: () => genuine }, options, Date.now());
  assert.throws(() => verifyPeer({ getPeerCertificate: () => ({}) }, options, Date.now()), /no certificate/);
  assert.throws(() => verifyPeer({ getPeerCertificate: () => null }, options, Date.now()), /no certificate/);
  const leafAsAnchor = { ...names, raw: der(certs.server.certPem), issuerCertificate: anchor };
  assert.throws(
    () =>
      verifyPeer(
        { getPeerCertificate: () => leafAsAnchor },
        { serverName: 'localhost', pin: certs.hub.pin.replace(/^./, (c) => (c === '0' ? '1' : '0')) },
        Date.now(),
      ),
    /matches the pin/,
  );
});

test('an identity with the wrong pin refuses the genuine Hub, and says so without writing', { skip }, async (t) => {
  const certs = certificates(t);
  const hub = await hubOnTls(t, certs, hostsReply);
  const client = await operatorClient(certs, hub, 'localhost', {}, { pin: '00'.repeat(32) });
  await assert.rejects(client.hostsPage(), { code: 'transport' });
  await new Promise((resolve) => setTimeout(resolve, 50));
  assert.equal(hub.bytes, 0);
});

test('the validity period of the server certificate is checked against the clock', { skip }, async (t) => {
  const certs = certificates(t);
  const hub = await hubOnTls(t, certs, hostsReply);
  const identity = parseIdentity(identityText(certs));
  const { keyPem, certificatePem } = credentialsOf(identity);
  const [host, port] = hub.address.split(':');
  const socket = tls.connect({
    host,
    port: Number(port),
    servername: 'localhost',
    key: keyPem,
    cert: certificatePem,
    rejectUnauthorized: false,
    minVersion: 'TLSv1.3',
  });
  await new Promise((resolve, reject) => {
    socket.once('secureConnect', resolve);
    socket.once('error', reject);
  });
  const options = { serverName: 'localhost', pin: certs.hub.pin };
  verifyPeer(socket, options, Date.now());
  assert.throws(() => verifyPeer(socket, options, Date.now() + 3 * 86_400_000), /not valid at this time/);
  assert.throws(() => verifyPeer(socket, options, Date.now() - 3 * 86_400_000), /not valid at this time/);
  socket.destroy();
});

test('a Hub that does not accept the certificate of the identity is an error, not a reply', { skip }, async (t) => {
  const certs = certificates(t);
  const hub = await hubOnTls(t, certs, hostsReply, certs.server, { ca: [certs.rogue.certPem] });
  const client = await operatorClient(certs, hub);
  await assert.rejects(client.hostsPage(), (error) => {
    assert.ok(error instanceof SdkError);
    assert.ok(['transport', 'io', 'protocol'].includes(error.code), error.code);
    return true;
  });
  assert.equal(hub.requests.length, 0);
});

test('a Hub that speaks only TLS 1.2 is refused', { skip }, async (t) => {
  const certs = certificates(t);
  const hub = await hubOnTls(t, certs, hostsReply, certs.server, {
    minVersion: 'TLSv1.2',
    maxVersion: 'TLSv1.2',
  });
  const client = await operatorClient(certs, hub);
  await assert.rejects(client.hostsPage(), { code: 'transport' });
  assert.equal(hub.requests.length, 0);
});

test('a port that refuses connections is a connect error and a silent one is a connect timeout', { skip }, async (t) => {
  const certs = certificates(t);
  const closed = net.createServer();
  await new Promise((resolve) => closed.listen(0, '127.0.0.1', resolve));
  const port = closed.address().port;
  await new Promise((resolve) => closed.close(resolve));
  const refused = await operatorClient(certs, { address: `127.0.0.1:${port}` });
  await assert.rejects(refused.status(), { code: 'connect' });

  const sockets = new Set();
  const silent = net.createServer((socket) => {
    sockets.add(socket);
    socket.on('error', () => {});
  });
  await new Promise((resolve) => silent.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    for (const socket of sockets) {
      socket.destroy();
    }
    silent.close();
  });
  const stalled = await operatorClient(
    certs,
    { address: `127.0.0.1:${silent.address().port}` },
    'localhost',
    { limits: { connectTimeoutMs: 300 } },
  );
  const started = performance.now();
  await assert.rejects(stalled.status(), { code: 'timeout', phase: 'connect' });
  assert.ok(performance.now() - started < 3000);
});

test('an address that is not host:port is refused when the client is built', { skip }, async (t) => {
  const certs = certificates(t);
  const file = identityFile(certs);
  for (const address of ['', 'localhost', 'localhost:0', 'localhost:70000', ':80', 'a:b:80', 'host:port']) {
    await assert.rejects(Client.remoteFromFile(address, 'localhost', file), { code: 'config' }, address);
  }
  await assert.rejects(Client.remoteFromFile('127.0.0.1:1', '', file), { code: 'config' });
  const ok = await Client.remoteFromFile('[::1]:8443', 'localhost', file);
  assert.equal(ok.target.address, '[::1]:8443');
});
