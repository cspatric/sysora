import { X509Certificate, createHash } from 'node:crypto';
import { checkServerIdentity } from 'node:tls';

import { transport } from './errors.js';

const SERVER_AUTH = '1.3.6.1.5.5.7.3.1';
const MAX_CHAIN = 8;

export function sha256Hex(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function refuse(message) {
  return transport(message);
}

function presented(socket) {
  const top = socket.getPeerCertificate(true);
  if (!top || !top.raw) {
    throw refuse('the Hub presented no certificate');
  }
  const chain = [];
  let cursor = top;
  while (cursor && cursor.raw && chain.length < MAX_CHAIN) {
    chain.push(cursor.raw);
    if (cursor.issuerCertificate === cursor) {
      break;
    }
    cursor = cursor.issuerCertificate;
  }
  return { top, chain };
}

export function verifyPeer(socket, { serverName, pin }, nowMs) {
  const { top, chain } = presented(socket);
  const anchorBytes = chain.slice(1).find((der) => sha256Hex(der) === pin);
  if (!anchorBytes) {
    throw refuse('no certificate of the chain matches the pin of the identity');
  }
  let leaf;
  let anchor;
  try {
    leaf = new X509Certificate(chain[0]);
    anchor = new X509Certificate(anchorBytes);
  } catch {
    throw refuse('a certificate of the chain cannot be read');
  }
  if (!anchor.ca) {
    throw refuse('the pinned certificate is not a certificate authority');
  }
  if (!leaf.checkIssued(anchor) || !leaf.verify(anchor.publicKey)) {
    throw refuse('the server certificate was not issued by the pinned certificate');
  }
  const from = Date.parse(leaf.validFrom);
  const until = Date.parse(leaf.validTo);
  if (!(from <= nowMs && nowMs <= until)) {
    throw refuse('the server certificate is not valid at this time');
  }
  const usages = leaf.keyUsage;
  if (Array.isArray(usages) && usages.length > 0 && !usages.includes(SERVER_AUTH)) {
    throw refuse('the server certificate is not for a server');
  }
  if (checkServerIdentity(serverName, top) !== undefined) {
    throw refuse('the server certificate is not valid for the server name');
  }
}
