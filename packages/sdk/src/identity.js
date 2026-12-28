import { Buffer } from 'node:buffer';
import { X509Certificate, createPrivateKey } from 'node:crypto';
import { open } from 'node:fs/promises';

import { config } from './errors.js';
import { sha256Hex } from './pin.js';
import { checkId, checkTenant } from './query.js';

const MAX_IDENTITY_FILE_BYTES = 64 * 1024;
const BLOCK = /-----BEGIN ([A-Z0-9 ]+)-----([A-Za-z0-9+/=\s]*?)-----END \1-----/g;
const LABEL_INFO = 'SYSORA IDENTITY';
const LABEL_KEY = 'PRIVATE KEY';
const LABEL_CERTIFICATE = 'CERTIFICATE';
const HEX_PIN = /^[0-9a-f]{64}$/;

const credentials = new WeakMap();

export class Identity {
  constructor(token, fields, secret) {
    if (token !== credentials) {
      throw config('an identity comes from loadIdentity or parseIdentity');
    }
    this.hostId = fields.hostId;
    this.tenant = fields.tenant;
    this.hubPin = fields.hubPin;
    this.notAfterMs = fields.notAfterMs;
    this.renewAfterMs = fields.renewAfterMs;
    this.fingerprint = fields.fingerprint;
    credentials.set(this, secret);
    Object.freeze(this);
  }

  toJSON() {
    return {
      hostId: this.hostId,
      tenant: this.tenant,
      hubPin: this.hubPin,
      notAfterMs: this.notAfterMs,
      renewAfterMs: this.renewAfterMs,
      fingerprint: this.fingerprint,
    };
  }

  toString() {
    return `Identity { hostId: ${this.hostId}, tenant: ${this.tenant}, fingerprint: ${this.fingerprint} }`;
  }

  [Symbol.for('nodejs.util.inspect.custom')]() {
    return this.toString();
  }
}

export function credentialsOf(identity) {
  const secret = credentials.get(identity);
  if (!secret) {
    throw config('the identity is not one this client created');
  }
  return secret;
}

function pem(label, base64) {
  const lines = base64.match(/.{1,64}/g) ?? [];
  return `-----BEGIN ${label}-----\n${lines.join('\n')}\n-----END ${label}-----\n`;
}

function blocks(text) {
  const found = new Map();
  for (const match of text.matchAll(BLOCK)) {
    if (!found.has(match[1])) {
      found.set(match[1], match[2].replace(/\s+/g, ''));
    }
  }
  return found;
}

function field(info, name, check) {
  if (!check(info[name])) {
    throw config(`the identity metadata has no valid ${name}`);
  }
  return info[name];
}

export function parseIdentity(text) {
  if (typeof text !== 'string') {
    throw config('the identity must be the text of the PEM file');
  }
  const found = blocks(text);
  for (const [label, what] of [
    [LABEL_INFO, 'metadata'],
    [LABEL_KEY, 'private key'],
    [LABEL_CERTIFICATE, 'certificate'],
  ]) {
    if (!found.has(label)) {
      throw config(`the identity file has no ${what}`);
    }
  }
  let info;
  try {
    info = JSON.parse(Buffer.from(found.get(LABEL_INFO), 'base64').toString('utf8'));
  } catch {
    throw config('the identity metadata is not JSON');
  }
  if (info === null || typeof info !== 'object' || Array.isArray(info)) {
    throw config('the identity metadata is not an object');
  }
  const wholeNumber = (value) => Number.isSafeInteger(value) && value >= 0;
  const hostId = field(info, 'host_id', (value) => {
    try {
      checkId('a host id', value);
      return true;
    } catch {
      return false;
    }
  });
  const tenant = field(info, 'tenant', (value) => {
    try {
      checkTenant(value);
      return true;
    } catch {
      return false;
    }
  });
  const hubPin = field(info, 'hub_pin', (value) => typeof value === 'string' && HEX_PIN.test(value));
  const notAfterMs = field(info, 'not_after_ms', wholeNumber);
  const renewAfterMs = field(info, 'renew_after_ms', wholeNumber);
  const certificateBytes = Buffer.from(found.get(LABEL_CERTIFICATE), 'base64');
  const keyPem = pem(LABEL_KEY, found.get(LABEL_KEY));
  const certificatePem = pem(LABEL_CERTIFICATE, found.get(LABEL_CERTIFICATE));
  try {
    const certificate = new X509Certificate(certificateBytes);
    if (!certificate.checkPrivateKey(createPrivateKey(keyPem))) {
      throw new Error('mismatch');
    }
  } catch {
    throw config('the private key does not belong to the certificate of the identity');
  }
  return new Identity(
    credentials,
    { hostId, tenant, hubPin, notAfterMs, renewAfterMs, fingerprint: sha256Hex(certificateBytes) },
    { keyPem, certificatePem },
  );
}

export async function loadIdentity(path) {
  let handle;
  try {
    handle = await open(path, 'r');
  } catch (error) {
    throw config(`cannot open the identity file: ${error.code ?? 'unknown error'}`);
  }
  try {
    const details = await handle.stat();
    if (!details.isFile()) {
      throw config('the identity path is not a regular file');
    }
    if (process.platform !== 'win32' && (details.mode & 0o077) !== 0) {
      throw config('the identity file is readable by other users; run chmod 600 on it');
    }
    if (details.size > MAX_IDENTITY_FILE_BYTES) {
      throw config(`the identity file is larger than ${MAX_IDENTITY_FILE_BYTES} bytes`);
    }
    return parseIdentity(await handle.readFile({ encoding: 'utf8' }));
  } finally {
    await handle.close();
  }
}
