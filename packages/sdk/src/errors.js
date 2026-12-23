export const ErrorCode = Object.freeze({
  Config: 'config',
  Connect: 'connect',
  Transport: 'transport',
  Timeout: 'timeout',
  Io: 'io',
  TooLarge: 'too_large',
  Protocol: 'protocol',
  Redirect: 'redirect',
  Status: 'status',
  Forbidden: 'forbidden',
  Json: 'json',
});

const CAUSE_CHARS = 200;

export class SdkError extends Error {
  constructor(code, message, fields = {}, cause = undefined) {
    super(message, cause === undefined ? undefined : { cause });
    this.name = 'SdkError';
    this.code = code;
    for (const key of ['status', 'phase', 'limit', 'hubMessage']) {
      if (Object.hasOwn(fields, key)) {
        this[key] = fields[key];
      }
    }
  }
}

export function plain(text, chars = CAUSE_CHARS) {
  return Array.from(String(text).replace(/\p{Cc}/gu, '')).slice(0, chars).join('');
}

function describe(cause) {
  if (cause !== null && typeof cause === 'object') {
    return plain(cause.code ?? cause.message ?? 'unknown');
  }
  return plain(cause);
}

export function config(message) {
  return new SdkError(ErrorCode.Config, `the client is not configured correctly: ${message}`);
}

export function connection(cause) {
  return new SdkError(
    ErrorCode.Connect,
    `cannot connect to the Hub: ${describe(cause)}`,
    {},
    cause,
  );
}

export function transport(message, cause = undefined) {
  return new SdkError(
    ErrorCode.Transport,
    `the secure connection to the Hub failed: ${plain(message)}`,
    {},
    cause,
  );
}

export function timeout(phase) {
  return new SdkError(
    ErrorCode.Timeout,
    `the Hub did not answer in time: ${phase} timeout`,
    { phase },
  );
}

export function io(cause) {
  return new SdkError(
    ErrorCode.Io,
    `i/o failure while talking to the Hub: ${describe(cause)}`,
    {},
    cause,
  );
}

export function tooLarge(limit) {
  return new SdkError(
    ErrorCode.TooLarge,
    `the reply is larger than the ${limit} bytes this client accepts`,
    { limit },
  );
}

export function protocol(message) {
  return new SdkError(ErrorCode.Protocol, `the Hub sent a reply this client refuses: ${message}`);
}

export function redirect(status) {
  return new SdkError(
    ErrorCode.Redirect,
    `the Hub answered with the redirect ${status}, which this client never follows`,
    { status },
  );
}

export function refused(status, message) {
  if (status === 403) {
    return new SdkError(
      ErrorCode.Forbidden,
      `the Hub refused the credential or the tenant: ${message}`,
      { status, hubMessage: message },
    );
  }
  return new SdkError(ErrorCode.Status, `the Hub answered ${status}: ${message}`, {
    status,
    hubMessage: message,
  });
}

export function json(message) {
  return new SdkError(ErrorCode.Json, `the Hub sent JSON this client cannot read: ${message}`);
}

