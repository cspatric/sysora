import { execFileSync } from 'node:child_process';
import { X509Certificate, createHash } from 'node:crypto';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import tls from 'node:tls';

export const opensslMissing = (() => {
  try {
    execFileSync('openssl', ['version'], { stdio: 'ignore' });
    return false;
  } catch {
    return 'openssl is not installed, so this test needs it and is skipped';
  }
})();

export function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sysora-sdk-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

export function json(status, value) {
  return { status, body: JSON.stringify(value) };
}

function readRequest(socket) {
  return new Promise((resolve, reject) => {
    let data = Buffer.alloc(0);
    const onData = (chunk) => {
      data = Buffer.concat([data, chunk]);
      const end = data.indexOf('\r\n\r\n');
      if (end < 0) {
        return;
      }
      socket.off('data', onData);
      const lines = data.subarray(0, end).toString('latin1').split('\r\n');
      const line = lines.shift();
      const headers = new Map(
        lines.map((entry) => {
          const colon = entry.indexOf(':');
          return [entry.slice(0, colon).toLowerCase(), entry.slice(colon + 1).trim()];
        }),
      );
      const [method, target] = line.split(' ');
      resolve({ line, method, target, headers });
    };
    socket.on('data', onData);
    socket.once('error', reject);
    socket.once('close', () => reject(new Error('closed')));
  });
}

function write(connection, spec) {
  if (spec.raw !== undefined) {
    connection.end(spec.raw);
    return;
  }
  const body = spec.body ?? '';
  connection.end(
    `HTTP/1.1 ${spec.status} X\r\nContent-Type: application/json\r\nContent-Length: ${Buffer.byteLength(body)}\r\nConnection: close\r\n\r\n${body}`,
  );
}

function track(state, handler) {
  return (connection) => {
    state.connections += 1;
    state.sockets.add(connection);
    connection.on('error', () => {});
    connection.on('close', () => state.sockets.delete(connection));
    readRequest(connection)
      .then(async (request) => {
        state.requests.push(request);
        const spec = await handler(request, connection, state);
        if (spec) {
          write(connection, spec);
        }
      })
      .catch(() => connection.destroy());
  };
}

function closing(server, state) {
  return () =>
    new Promise((resolve) => {
      for (const socket of state.sockets) {
        socket.destroy();
      }
      server.close(() => resolve());
    });
}

export async function hubOnUnix(t, handler) {
  const socket = path.join(tempDir(t), 'hub.sock');
  const state = { socket, requests: [], connections: 0, sockets: new Set() };
  const server = net.createServer();
  server.on('connection', track(state, handler));
  await new Promise((resolve) => server.listen(socket, resolve));
  t.after(closing(server, state));
  return state;
}

function openssl(args) {
  return execFileSync('openssl', args, { stdio: ['ignore', 'pipe', 'pipe'] });
}

function authority(dir, name, commonName) {
  const keyPath = path.join(dir, `${name}.key`);
  const certPath = path.join(dir, `${name}.pem`);
  openssl(['ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', keyPath]);
  openssl([
    'req', '-x509', '-new', '-key', keyPath, '-sha256', '-days', '2', '-subj', `/CN=${commonName}`,
    '-addext', 'basicConstraints=critical,CA:TRUE',
    '-addext', 'keyUsage=critical,keyCertSign,cRLSign',
    '-out', certPath,
  ]);
  const certPem = fs.readFileSync(certPath, 'utf8');
  const pin = createHash('sha256').update(new X509Certificate(certPem).raw).digest('hex');
  return { keyPath, certPath, certPem, pin };
}

function issue(dir, issuer, name, { commonName, alternativeNames, usage }) {
  const keyPath = path.join(dir, `${name}.key`);
  const pkcs8Path = path.join(dir, `${name}.p8`);
  const requestPath = path.join(dir, `${name}.csr`);
  const extensionsPath = path.join(dir, `${name}.ext`);
  const certPath = path.join(dir, `${name}.pem`);
  openssl(['ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', keyPath]);
  openssl(['pkcs8', '-topk8', '-nocrypt', '-in', keyPath, '-out', pkcs8Path]);
  openssl(['req', '-new', '-key', keyPath, '-subj', `/CN=${commonName}`, '-out', requestPath]);
  const lines = ['basicConstraints=CA:FALSE', `extendedKeyUsage=${usage}`];
  if (alternativeNames) {
    lines.push(`subjectAltName=${alternativeNames}`);
  }
  fs.writeFileSync(extensionsPath, `${lines.join('\n')}\n`);
  openssl([
    'x509', '-req', '-in', requestPath, '-CA', issuer.certPath, '-CAkey', issuer.keyPath,
    '-CAcreateserial', '-days', '1', '-sha256', '-extfile', extensionsPath, '-out', certPath,
  ]);
  return {
    keyPem: fs.readFileSync(pkcs8Path, 'utf8'),
    certPem: fs.readFileSync(certPath, 'utf8'),
  };
}

export function certificates(t) {
  const dir = tempDir(t);
  const hub = authority(dir, 'hub', 'Sysora Test Hub CA');
  const rogue = authority(dir, 'rogue', 'Sysora Test Rogue CA');
  const name = { commonName: 'localhost', alternativeNames: 'DNS:localhost,IP:127.0.0.1', usage: 'serverAuth' };
  const other = { commonName: 'elsewhere', alternativeNames: 'DNS:elsewhere.example', usage: 'serverAuth' };
  return {
    dir,
    hub,
    rogue,
    server: issue(dir, hub, 'server', name),
    forged: issue(dir, rogue, 'forged', name),
    elsewhere: issue(dir, hub, 'elsewhere', other),
    clientOnly: issue(dir, hub, 'clientonly', { ...name, usage: 'clientAuth' }),
    operator: issue(dir, hub, 'operator', { commonName: 'op_test', usage: 'clientAuth' }),
  };
}

function block(label, bytes) {
  const lines = bytes.toString('base64').match(/.{1,64}/g).join('\r\n');
  return `-----BEGIN ${label}-----\r\n${lines}\r\n-----END ${label}-----\r\n`;
}

function derOf(pem) {
  return Buffer.from(pem.replace(/-----[A-Z ]+-----/g, '').replace(/\s+/g, ''), 'base64');
}

export function identityText(certs, { tenant = 'acme', hostId = 'op_test', pin = certs.hub.pin } = {}) {
  const notAfter = Date.now() + 86_400_000;
  const info = JSON.stringify({
    host_id: hostId,
    tenant,
    hub_pin: pin,
    not_after_ms: notAfter,
    renew_after_ms: notAfter - 3_600_000,
  });
  return (
    block('SYSORA IDENTITY', Buffer.from(info)) +
    block('PRIVATE KEY', derOf(certs.operator.keyPem)) +
    block('CERTIFICATE', derOf(certs.operator.certPem))
  );
}

export function identityFile(certs, options = {}, mode = 0o600) {
  const file = path.join(certs.dir, `identity-${Math.random().toString(16).slice(2)}.pem`);
  fs.writeFileSync(file, identityText(certs, options), { mode });
  fs.chmodSync(file, mode);
  return file;
}

export async function hubOnTls(t, certs, handler, presented = certs.server, options = {}) {
  const state = { requests: [], connections: 0, sockets: new Set(), peers: [], bytes: 0 };
  const server = tls.createServer({
    key: presented.keyPem,
    cert: presented.chainPem ?? presented.certPem + certs.hub.certPem,
    ca: [certs.hub.certPem],
    requestCert: true,
    rejectUnauthorized: true,
    minVersion: 'TLSv1.3',
    ALPNProtocols: ['http/1.1'],
    ...options,
  });
  server.on('tlsClientError', () => {});
  server.on('secureConnection', (socket) => {
    state.peers.push({
      authorized: socket.authorized,
      commonName: socket.getPeerCertificate().subject?.CN,
      alpn: socket.alpnProtocol,
      protocol: socket.getProtocol(),
    });
    socket.on('data', (chunk) => {
      state.bytes += chunk.length;
    });
  });
  server.on('secureConnection', track(state, handler));
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  state.address = `127.0.0.1:${server.address().port}`;
  t.after(closing(server, state));
  return state;
}
