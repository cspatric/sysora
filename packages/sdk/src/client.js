import { performance } from 'node:perf_hooks';

import { parseAddress, openRemote, openUnix } from './connect.js';
import { config, json, protocol, refused } from './errors.js';
import { loadIdentity } from './identity.js';
import { resolveLimits } from './limits.js';
import {
  MAX_CURSOR_BYTES,
  MAX_ID_BYTES,
  checkCursor,
  checkId,
  checkProgress,
  checkTenant,
  target,
} from './query.js';
import { errorMessage, exchange, requestBytes } from './wire.js';

const CONSTRUCTION = Symbol('construction');
const UNIX_AUTHORITY = 'sysora-hub';
const FROM_BEGINNING = '0..';
const FROM_HEAD = 'head';

function object(value, what) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    throw json(`${what} is not an object`);
  }
  return value;
}

function list(value, what) {
  if (!Array.isArray(value)) {
    throw json(`${what} is not a list`);
  }
  for (const item of value) {
    object(item, `an element of ${what}`);
  }
  return value;
}

function nextOf(value) {
  if (value === undefined || value === null) {
    return null;
  }
  if (typeof value !== 'string') {
    throw json('next is not text');
  }
  return value;
}

function queryOf(query) {
  if (query === null || typeof query !== 'object' || Array.isArray(query)) {
    throw config('an incident query must be an object');
  }
  for (const key of Object.keys(query)) {
    if (key !== 'host' && key !== 'openOnly') {
      throw config(`${key} is not a field of an incident query`);
    }
  }
  if (query.host !== undefined) {
    checkId('a host id', query.host);
  }
  if (query.openOnly !== undefined && typeof query.openOnly !== 'boolean') {
    throw config('openOnly must be true or false');
  }
  return { host: query.host, openOnly: query.openOnly === true };
}

function pause(ms, signal) {
  return new Promise((resolve) => {
    if (signal?.aborted) {
      resolve(false);
      return;
    }
    const stop = () => {
      clearTimeout(timer);
      resolve(false);
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener('abort', stop);
      resolve(true);
    }, ms);
    signal?.addEventListener('abort', stop, { once: true });
  });
}

export function caseDocument(caseFile) {
  const content = caseFile?.content;
  if (content !== null && typeof content === 'object' && !Array.isArray(content)) {
    return content;
  }
  if (typeof content === 'string') {
    try {
      const parsed = JSON.parse(content);
      return parsed !== null && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : null;
    } catch {
      return null;
    }
  }
  return null;
}

export class Follower {
  #feed;
  #limits;
  #cursor;
  #lastPoll = null;

  constructor(token, feed, limits, cursor) {
    if (token !== CONSTRUCTION) {
      throw config('a follower comes from Client.follow');
    }
    this.#feed = feed;
    this.#limits = limits;
    this.#cursor = cursor;
  }

  get cursor() {
    return this.#cursor;
  }

  get intervalMs() {
    return this.#limits.followIntervalMs;
  }

  async #wait(signal) {
    if (signal?.aborted) {
      return false;
    }
    if (this.#lastPoll === null) {
      return true;
    }
    const left = this.#lastPoll + this.#limits.followIntervalMs - performance.now();
    return left <= 0 ? true : pause(left, signal);
  }

  async poll({ signal } = {}) {
    if (!(await this.#wait(signal))) {
      return null;
    }
    this.#lastPoll = performance.now();
    const collected = [];
    for (;;) {
      const page = await this.#feed(this.#cursor);
      if (page.next === null) {
        throw protocol('the Hub sent no cursor for the change feed');
      }
      checkCursor(page.next);
      this.#cursor = page.next;
      collected.push(...page.incidents);
      if (page.incidents.length < this.#limits.pageSize || collected.length >= this.#limits.maxItems) {
        return collected;
      }
    }
  }

  async *changes({ signal } = {}) {
    for (;;) {
      const batch = await this.poll({ signal });
      if (batch === null) {
        return;
      }
      if (batch.length > 0) {
        yield batch;
      }
    }
  }
}

export class Client {
  #route;
  #tenant;
  #limits;

  constructor(token, route, tenant, limits) {
    if (token !== CONSTRUCTION) {
      throw config('a client comes from Client.unix, Client.remote or Client.remoteFromFile');
    }
    this.#route = route;
    this.#tenant = tenant;
    this.#limits = limits;
  }

  static unix(socket, tenant, options = {}) {
    if (typeof socket !== 'string' || socket.length === 0) {
      throw config('the socket path must be text');
    }
    checkTenant(tenant);
    return new Client(
      CONSTRUCTION,
      { kind: 'unix', socket, authority: UNIX_AUTHORITY },
      tenant,
      resolveLimits(options.limits),
    );
  }

  static remote({ address, serverName, identity }, options = {}) {
    if (typeof serverName !== 'string' || serverName.length === 0) {
      throw config('a remote Hub needs an address and a server name');
    }
    if (identity === null || typeof identity !== 'object') {
      throw config('a remote Hub needs an identity');
    }
    const { host, port } = parseAddress(address);
    return new Client(
      CONSTRUCTION,
      { kind: 'remote', address, host, port, serverName, identity, authority: serverName },
      undefined,
      resolveLimits(options.limits),
    );
  }

  static async remoteFromFile(address, serverName, identityPath, options = {}) {
    const identity = await loadIdentity(identityPath);
    return Client.remote({ address, serverName, identity }, options);
  }

  withTenant(tenant) {
    checkTenant(tenant);
    return new Client(CONSTRUCTION, this.#route, tenant, this.#limits);
  }

  withLimits(limits) {
    return new Client(CONSTRUCTION, this.#route, this.#tenant, resolveLimits(limits));
  }

  get limits() {
    return this.#limits;
  }

  get tenant() {
    return this.#tenant ?? null;
  }

  get credentialTenant() {
    return this.#route.kind === 'remote' ? this.#route.identity.tenant : null;
  }

  get target() {
    if (this.#route.kind === 'unix') {
      return { kind: 'unix', socket: this.#route.socket };
    }
    const { address, serverName, identity } = this.#route;
    return {
      kind: 'remote',
      address,
      serverName,
      hostId: identity.hostId,
      tenant: identity.tenant,
      hubPin: identity.hubPin,
      fingerprint: identity.fingerprint,
    };
  }

  toJSON() {
    return { target: this.target, tenant: this.tenant, limits: this.#limits };
  }

  [Symbol.for('nodejs.util.inspect.custom')]() {
    return `Client ${JSON.stringify(this.toJSON())}`;
  }

  #scoped() {
    if (this.#route.kind === 'unix' && this.#tenant === undefined) {
      throw config('the local socket serves every tenant, so the client needs one');
    }
    return this.#tenant === undefined ? [] : [['tenant', this.#tenant]];
  }

  async #call(path) {
    requestBytes(path, this.#route.authority);
    const socket =
      this.#route.kind === 'unix'
        ? await openUnix(this.#route.socket, this.#limits)
        : await openRemote(this.#route, this.#limits);
    return exchange(socket, path, this.#route.authority, this.#limits);
  }

  #decode(reply) {
    try {
      return JSON.parse(reply.body.toString('utf8'));
    } catch (error) {
      throw json(error instanceof SyntaxError ? 'the body is not valid JSON' : 'the body is nested too deeply');
    }
  }

  async #fetch(path) {
    const reply = await this.#call(path);
    if (reply.status === 200) {
      return this.#decode(reply);
    }
    throw refused(reply.status, errorMessage(reply.body));
  }

  async #fetchOptional(path) {
    const reply = await this.#call(path);
    if (reply.status === 200) {
      return this.#decode(reply);
    }
    if (reply.status === 404) {
      return null;
    }
    throw refused(reply.status, errorMessage(reply.body));
  }

  async status() {
    return object(await this.#fetch(target('/v1/status', [])), 'the status');
  }

  async tenants() {
    const body = object(await this.#fetch(target('/v1/tenants', [])), 'the reply');
    if (!Array.isArray(body.tenants) || body.tenants.some((name) => typeof name !== 'string')) {
      throw json('tenants is not a list of names');
    }
    return body.tenants;
  }

  async hostsPage(after = null) {
    if (after !== null) {
      checkId('a host cursor', after);
    }
    const params = [...this.#scoped(), ['limit', this.#limits.pageSize]];
    if (after !== null) {
      params.push(['after', after]);
    }
    const body = object(await this.#fetch(target('/v1/hosts', params)), 'the reply');
    return { hosts: list(body.hosts, 'hosts'), next: nextOf(body.next) };
  }

  async hosts() {
    const items = [];
    let after = null;
    for (;;) {
      const page = await this.hostsPage(after);
      items.push(...page.hosts);
      if (page.next === null) {
        return { items, truncated: false };
      }
      checkProgress(page.next, after, page.hosts.length === 0, MAX_ID_BYTES);
      if (items.length >= this.#limits.maxItems) {
        return { items: items.slice(0, this.#limits.maxItems), truncated: true };
      }
      after = page.next;
    }
  }

  async host(id) {
    checkId('a host id', id);
    const params = [...this.#scoped(), ['host', id], ['limit', 1]];
    const body = object(await this.#fetch(target('/v1/hosts', params)), 'the reply');
    return list(body.hosts, 'hosts')[0] ?? null;
  }

  async hostStatus(id) {
    checkId('a host id', id);
    const body = await this.#fetchOptional(target('/v1/hosts/status', [...this.#scoped(), ['host', id]]));
    return body === null ? null : object(body, 'the host status');
  }

  async incidentsPage(query = {}, before = null) {
    const { host, openOnly } = queryOf(query);
    if (before !== null) {
      checkCursor(before);
    }
    const params = [...this.#scoped()];
    if (openOnly) {
      params.push(['open', 'true']);
    }
    if (host !== undefined) {
      params.push(['host', host]);
    }
    params.push(['limit', this.#limits.pageSize]);
    if (before !== null) {
      params.push(['before', before]);
    }
    const body = object(await this.#fetch(target('/v1/incidents', params)), 'the reply');
    return { incidents: list(body.incidents, 'incidents'), next: nextOf(body.next) };
  }

  async incidents(query = {}) {
    const items = [];
    let before = null;
    for (;;) {
      const page = await this.incidentsPage(query, before);
      items.push(...page.incidents);
      if (page.next === null) {
        return { items, truncated: false };
      }
      checkProgress(page.next, before, page.incidents.length === 0, MAX_CURSOR_BYTES);
      if (items.length >= this.#limits.maxItems) {
        return { items: items.slice(0, this.#limits.maxItems), truncated: true };
      }
      before = page.next;
    }
  }

  async incident(host, id) {
    checkId('a host id', host);
    checkId('an incident id', id);
    const params = [...this.#scoped(), ['host', host], ['id', id], ['limit', 1]];
    const body = object(await this.#fetch(target('/v1/incidents', params)), 'the reply');
    return list(body.incidents, 'incidents')[0] ?? null;
  }

  async caseFile(host, id) {
    checkId('a host id', host);
    checkId('an incident id', id);
    const body = await this.#fetchOptional(
      target('/v1/cases', [...this.#scoped(), ['host', host], ['id', id]]),
    );
    return body === null ? null : object(body, 'the case file');
  }

  async #feed(query, since) {
    checkCursor(since);
    const params = [...this.#scoped()];
    if (query.host !== undefined) {
      params.push(['host', query.host]);
    }
    params.push(['limit', this.#limits.pageSize], ['since', since]);
    const body = object(await this.#fetch(target('/v1/incidents', params)), 'the reply');
    return { incidents: list(body.incidents, 'incidents'), next: nextOf(body.next) };
  }

  follow(query = {}, start = 'head') {
    const checked = queryOf(query);
    let cursor;
    if (start === 'head') {
      cursor = FROM_HEAD;
    } else if (start === 'beginning') {
      cursor = FROM_BEGINNING;
    } else if (start !== null && typeof start === 'object' && typeof start.cursor === 'string') {
      checkCursor(start.cursor);
      cursor = start.cursor;
    } else {
      throw config("start must be 'head', 'beginning' or { cursor }");
    }
    return new Follower(CONSTRUCTION, (since) => this.#feed(checked, since), this.#limits, cursor);
  }
}
