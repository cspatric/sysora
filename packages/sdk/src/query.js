import { Buffer } from 'node:buffer';

import { config, protocol } from './errors.js';

export const MAX_ID_BYTES = 128;
export const MAX_NAME_BYTES = 64;
export const MAX_CURSOR_BYTES = 1024;

const UNRESERVED = /^[A-Za-z0-9\-_.~]$/;
const TENANT = /^[A-Za-z0-9._-]{1,64}$/;

function bytesOf(text) {
  return Buffer.byteLength(text, 'utf8');
}

export function encode(text) {
  let out = '';
  for (const byte of Buffer.from(text, 'utf8')) {
    const character = String.fromCharCode(byte);
    out += UNRESERVED.test(character)
      ? character
      : `%${byte.toString(16).toUpperCase().padStart(2, '0')}`;
  }
  return out;
}

export function checkId(kind, text) {
  if (typeof text !== 'string' || text.length === 0 || bytesOf(text) > MAX_ID_BYTES) {
    throw config(`${kind} must be from 1 to ${MAX_ID_BYTES} bytes`);
  }
}

export function checkTenant(text) {
  if (typeof text !== 'string' || !TENANT.test(text)) {
    throw config('a tenant is 1 to 64 characters from letters, digits, dot, underscore and dash');
  }
}

export function checkCursor(text) {
  if (typeof text !== 'string' || text.length === 0 || bytesOf(text) > MAX_CURSOR_BYTES) {
    throw protocol('the Hub sent a cursor this client will not use');
  }
}

export function checkProgress(next, current, empty, max) {
  if (typeof next !== 'string' || next.length === 0 || bytesOf(next) > max) {
    throw protocol('the Hub sent a cursor this client will not use');
  }
  if (empty || current === next) {
    throw protocol('the Hub sent a cursor that does not advance');
  }
}

export function target(path, params) {
  let out = path;
  params.forEach(([key, value], index) => {
    out += `${index === 0 ? '?' : '&'}${key}=${encode(String(value))}`;
  });
  return out;
}
