import { Buffer } from 'node:buffer';

import { config, io, plain, protocol, redirect, timeout, tooLarge, transport } from './errors.js';

const MAX_HEADERS = 100;
const ERROR_MESSAGE_CHARS = 200;
const HEAD_END = Buffer.from('\r\n\r\n', 'latin1');
const TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const VISIBLE = /^[\x21-\x7e]+$/;
const DIGITS = /^[0-9]{1,19}$/;
const decoder = new TextDecoder('utf-8', { fatal: true });

export function requestBytes(target, authority) {
  if (!target.startsWith('/') || !VISIBLE.test(target) || !VISIBLE.test(authority)) {
    throw config('the request target or host name is not plain ASCII');
  }
  return Buffer.from(
    `GET ${target} HTTP/1.1\r\nHost: ${authority}\r\nAccept: application/json\r\nConnection: close\r\n\r\n`,
    'latin1',
  );
}

function parseLength(value) {
  const trimmed = value.replace(/^[ \t]+|[ \t]+$/g, '');
  if (!DIGITS.test(trimmed)) {
    throw protocol('the Content-Length is not a plain number');
  }
  return Number(trimmed);
}

export function parseHead(bytes) {
  let text;
  try {
    text = decoder.decode(bytes);
  } catch {
    throw protocol('the response head is not text');
  }
  const lines = text.split('\r\n');
  const parts = (lines.shift() ?? '').split(' ');
  if (parts[0] !== 'HTTP/1.1' && parts[0] !== 'HTTP/1.0') {
    throw protocol('the status line does not name HTTP/1.0 or HTTP/1.1');
  }
  if (!/^[0-9]{3}$/.test(parts[1] ?? '')) {
    throw protocol('the status code is not three digits');
  }
  const status = Number(parts[1]);
  let length = null;
  for (const [count, line] of lines.entries()) {
    if (count >= MAX_HEADERS) {
      throw protocol('the response has too many headers');
    }
    if (line.startsWith(' ') || line.startsWith('\t')) {
      throw protocol('a folded header line is not accepted');
    }
    const colon = line.indexOf(':');
    if (colon < 0) {
      throw protocol('a header line has no colon');
    }
    const name = line.slice(0, colon);
    const value = line.slice(colon + 1);
    if (!TOKEN.test(name)) {
      throw protocol('a header name is not a token');
    }
    switch (name.toLowerCase()) {
      case 'content-length':
        if (length !== null) {
          throw protocol('the response repeats Content-Length');
        }
        length = parseLength(value);
        break;
      case 'transfer-encoding':
        throw protocol('a transfer encoding is not supported');
      case 'content-encoding':
        if (value.trim().toLowerCase() !== 'identity') {
          throw protocol('a content encoding is not supported');
        }
        break;
      default:
    }
  }
  return { status, length };
}

export function errorMessage(body) {
  try {
    const value = JSON.parse(body.toString('utf8'));
    if (value !== null && typeof value === 'object' && typeof value.error === 'string') {
      return plain(value.error, ERROR_MESSAGE_CHARS);
    }
  } catch {
    return '';
  }
  return '';
}

function classify(error) {
  const code = typeof error?.code === 'string' ? error.code : '';
  if (code.startsWith('ERR_SSL') || code.startsWith('ERR_TLS') || /alert/i.test(error?.message ?? '')) {
    return transport(error?.code ?? error?.message ?? 'unknown', error);
  }
  return io(error);
}

export function exchange(socket, target, authority, limits) {
  return new Promise((resolve, reject) => {
    let request;
    try {
      request = requestBytes(target, authority);
    } catch (error) {
      socket.destroy();
      reject(error);
      return;
    }
    let settled = false;
    let timer = null;
    let buffered = Buffer.alloc(0);
    let phase = 'head';
    let status = 0;
    let length = 0;
    let received = 0;
    const parts = [];

    const finish = (error, value) => {
      if (settled) {
        return;
      }
      settled = true;
      clearTimeout(timer);
      socket.destroy();
      if (error) {
        reject(error);
      } else {
        resolve(value);
      }
    };
    const arm = (ms, name) => {
      clearTimeout(timer);
      timer = setTimeout(() => finish(timeout(name)), ms);
    };
    const consume = (bytes) => {
      const take = Math.min(bytes.length, length - received);
      if (take > 0) {
        parts.push(bytes.subarray(0, take));
        received += take;
      }
      if (received >= length) {
        finish(null, { status, body: Buffer.concat(parts) });
      }
    };
    const onHead = (end, joined) => {
      if (end + 4 > limits.maxHeadBytes) {
        finish(tooLarge(limits.maxHeadBytes));
        return;
      }
      let head;
      try {
        head = parseHead(joined.subarray(0, end));
      } catch (error) {
        finish(error);
        return;
      }
      if (head.status >= 300 && head.status < 400) {
        finish(redirect(head.status));
        return;
      }
      if (head.status < 200) {
        finish(protocol('an interim response is not supported'));
        return;
      }
      if (head.length === null) {
        finish(protocol('the reply has no Content-Length'));
        return;
      }
      if (head.length > limits.maxBodyBytes) {
        finish(tooLarge(limits.maxBodyBytes));
        return;
      }
      status = head.status;
      length = head.length;
      phase = 'body';
      arm(limits.bodyTimeoutMs, 'body');
      consume(joined.subarray(end + 4));
    };

    socket.on('data', (chunk) => {
      if (settled) {
        return;
      }
      if (phase === 'body') {
        consume(chunk);
        return;
      }
      const joined = Buffer.concat([buffered, chunk]);
      const end = joined.indexOf(HEAD_END);
      if (end >= 0) {
        onHead(end, joined);
      } else if (joined.length >= limits.maxHeadBytes) {
        finish(tooLarge(limits.maxHeadBytes));
      } else {
        buffered = joined;
      }
    });
    const closed = () => {
      finish(
        phase === 'head'
          ? protocol('the connection closed before the end of the response head')
          : protocol('the body is shorter than its Content-Length'),
      );
    };
    socket.on('end', closed);
    socket.on('close', closed);
    socket.on('error', (error) => finish(classify(error)));

    arm(limits.requestTimeoutMs, 'request');
    socket.write(request, (error) => {
      if (error) {
        finish(classify(error));
      }
    });
  });
}
