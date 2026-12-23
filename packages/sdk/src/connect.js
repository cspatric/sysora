import net from 'node:net';
import tls from 'node:tls';

import { config, connection, timeout, transport } from './errors.js';
import { credentialsOf } from './identity.js';
import { verifyPeer } from './pin.js';

export function parseAddress(address) {
  const match = /^(?:\[([^\]]+)\]|([^:[\]]+)):([0-9]{1,5})$/.exec(address);
  const port = match ? Number(match[3]) : 0;
  if (!match || port < 1 || port > 65_535) {
    throw config('the address must be host:port or [ipv6]:port');
  }
  return { host: match[1] ?? match[2], port };
}

function guarded(socket, limits, attempt) {
  return new Promise((resolve, reject) => {
    let timer = null;
    const settle = (error, value) => {
      clearTimeout(timer);
      socket.removeListener('error', onError);
      if (error) {
        socket.destroy();
        reject(error);
      } else {
        resolve(value);
      }
    };
    const onError = (error) => settle(attempt.refusal(error));
    socket.on('error', () => {});
    socket.once('error', onError);
    timer = setTimeout(() => settle(timeout('connect')), limits.connectTimeoutMs);
    attempt.start(settle);
  });
}

export function openUnix(path, limits) {
  const socket = net.createConnection({ path });
  return guarded(socket, limits, {
    refusal: (error) => connection(error),
    start: (settle) => socket.once('connect', () => settle(null, socket)),
  });
}

export function openRemote({ host, port, serverName, identity }, limits) {
  const { keyPem, certificatePem } = credentialsOf(identity);
  const options = {
    host,
    port,
    cert: certificatePem,
    key: keyPem,
    minVersion: 'TLSv1.3',
    maxVersion: 'TLSv1.3',
    ALPNProtocols: ['http/1.1'],
    rejectUnauthorized: false,
  };
  if (!net.isIP(serverName)) {
    options.servername = serverName;
  }
  let reached = false;
  const socket = tls.connect(options);
  socket.once('connect', () => {
    reached = true;
  });
  return guarded(socket, limits, {
    refusal: (error) =>
      reached ? transport(error?.code ?? error?.message ?? 'unknown', error) : connection(error),
    start: (settle) =>
      socket.once('secureConnect', () => {
        try {
          verifyPeer(socket, { serverName, pin: identity.hubPin }, Date.now());
        } catch (error) {
          settle(error);
          return;
        }
        settle(null, socket);
      }),
  });
}
