import { config } from './errors.js';

export const DEFAULT_LIMITS = Object.freeze({
  pageSize: 100,
  maxItems: 10_000,
  maxBodyBytes: 16 * 1024 * 1024,
  maxHeadBytes: 16 * 1024,
  connectTimeoutMs: 5_000,
  requestTimeoutMs: 10_000,
  bodyTimeoutMs: 20_000,
  followIntervalMs: 5_000,
});

export const HARD_LIMITS = Object.freeze({
  pageSize: 1_000,
  maxItems: 100_000,
  maxBodyBytes: 64 * 1024 * 1024,
  maxHeadBytes: 64 * 1024,
  connectTimeoutMs: 300_000,
  requestTimeoutMs: 300_000,
  bodyTimeoutMs: 300_000,
  followIntervalMs: 3_600_000,
});

export const MIN_FOLLOW_INTERVAL_MS = 500;

export function resolveLimits(overrides = {}) {
  if (overrides === null || typeof overrides !== 'object' || Array.isArray(overrides)) {
    throw config('limits must be an object');
  }
  const merged = { ...DEFAULT_LIMITS };
  for (const [key, value] of Object.entries(overrides)) {
    if (!Object.hasOwn(DEFAULT_LIMITS, key)) {
      throw config(`${key} is not a limit of this client`);
    }
    merged[key] = value;
  }
  for (const [key, value] of Object.entries(merged)) {
    const floor = key === 'followIntervalMs' ? MIN_FOLLOW_INTERVAL_MS : 1;
    if (!Number.isSafeInteger(value) || value < floor || value > HARD_LIMITS[key]) {
      throw config(`${key} must be an integer from ${floor} to ${HARD_LIMITS[key]}, not ${String(value)}`);
    }
  }
  return Object.freeze(merged);
}
