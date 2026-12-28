export type ErrorCodeName =
  | 'config'
  | 'connect'
  | 'transport'
  | 'timeout'
  | 'io'
  | 'too_large'
  | 'protocol'
  | 'redirect'
  | 'status'
  | 'forbidden'
  | 'json';

export declare const ErrorCode: Readonly<{
  Config: 'config';
  Connect: 'connect';
  Transport: 'transport';
  Timeout: 'timeout';
  Io: 'io';
  TooLarge: 'too_large';
  Protocol: 'protocol';
  Redirect: 'redirect';
  Status: 'status';
  Forbidden: 'forbidden';
  Json: 'json';
}>;

export declare class SdkError extends Error {
  constructor(
    code: ErrorCodeName,
    message: string,
    fields?: { status?: number; phase?: string; limit?: number; hubMessage?: string },
    cause?: unknown,
  );
  readonly name: 'SdkError';
  readonly code: ErrorCodeName;
  readonly status?: number;
  readonly phase?: 'connect' | 'request' | 'body';
  readonly limit?: number;
  readonly hubMessage?: string;
}

export interface Limits {
  pageSize: number;
  maxItems: number;
  maxBodyBytes: number;
  maxHeadBytes: number;
  connectTimeoutMs: number;
  requestTimeoutMs: number;
  bodyTimeoutMs: number;
  followIntervalMs: number;
}

export declare const DEFAULT_LIMITS: Readonly<Limits>;
export declare const HARD_LIMITS: Readonly<Limits>;
export declare const MIN_FOLLOW_INTERVAL_MS: 500;
export declare function resolveLimits(overrides?: Partial<Limits>): Readonly<Limits>;

export interface IdentityFields {
  hostId: string;
  tenant: string;
  hubPin: string;
  notAfterMs: number;
  renewAfterMs: number;
  fingerprint: string;
}

export declare class Identity implements IdentityFields {
  private constructor();
  readonly hostId: string;
  readonly tenant: string;
  readonly hubPin: string;
  readonly notAfterMs: number;
  readonly renewAfterMs: number;
  readonly fingerprint: string;
  toJSON(): IdentityFields;
  toString(): string;
}

export declare function parseIdentity(text: string): Identity;
export declare function loadIdentity(path: string): Promise<Identity>;

export interface HubStatus {
  version?: string;
  uptime_seconds?: number;
  connected_hosts?: number;
  tenants?: number;
  tenant?: string;
  pin?: string;
  [field: string]: unknown;
}

export interface StatusSummary {
  version?: string;
  running?: boolean;
  ticks?: number;
  updated_at?: number;
  level?: string;
  open_incidents?: number;
  omitted?: string[];
  [field: string]: unknown;
}

export interface Host {
  host_id: string;
  name?: string;
  last_seen_ms?: number;
  seconds_since_seen?: number | null;
  agent_version?: string;
  boot_id?: string;
  resource?: Record<string, string>;
  spool?: Record<string, number>;
  clock_skew_ms?: number;
  status?: StatusSummary | null;
  status_at_ms?: number | null;
  open_incidents?: number;
  credential?: string;
  connected?: boolean;
  [field: string]: unknown;
}

export interface HostStatus {
  host_id: string;
  boot_id?: string;
  seq?: number;
  at_ms?: number;
  status?: unknown;
  [field: string]: unknown;
}

export interface IncidentMember {
  finding?: string;
  rule?: string;
  metric?: string;
  labels?: Record<string, string>;
  severity?: string;
  summary?: string;
  since?: number | null;
  cleared_at?: number | null;
  occurrences?: number | null;
  last_raised_at?: number | null;
  [field: string]: unknown;
}

export interface IncidentDetail {
  change?: string;
  resource?: Record<string, string>;
  incident?: {
    id?: string;
    domain?: string;
    severity?: string;
    peak_severity?: string;
    opened_at?: number | null;
    updated_at?: number | null;
    resolved_at?: number | null;
    members?: IncidentMember[];
    [field: string]: unknown;
  };
  [field: string]: unknown;
}

export interface Incident {
  host_id: string;
  id: string;
  domain?: string;
  severity?: string;
  opened_ms?: number;
  updated_ms?: number;
  resolved_ms?: number | null;
  received_ms?: number;
  state?: 'open' | 'resolved' | 'unresolved_at_restart' | (string & {});
  detail?: IncidentDetail | null;
  [field: string]: unknown;
}

export interface CaseFile {
  host_id: string;
  id: string;
  content_type?: string;
  content?: unknown;
  [field: string]: unknown;
}

export interface Hypothesis {
  mechanism?: string;
  belief?: number;
  supporting?: string[];
  contradicting?: string[];
  falsifying?: string[];
  [field: string]: unknown;
}

export interface CaseDocument {
  schema?: number;
  id?: string;
  opened_at?: number | null;
  trigger?: string;
  policy?: string;
  table_version?: number;
  stop?: string | null;
  leading?: string | null;
  leading_belief?: number;
  hypotheses?: Hypothesis[];
  evidence?: Array<{ probe?: string; fact?: string; holds?: boolean }>;
  probes?: Array<Record<string, unknown>>;
  cpu_micros?: number;
  wall_micros?: number;
  limitations?: string[];
  omitted?: string[];
  [field: string]: unknown;
}

export declare function caseDocument(caseFile: CaseFile | null | undefined): CaseDocument | null;

export interface HostPage {
  hosts: Host[];
  next: string | null;
}

export interface IncidentPage {
  incidents: Incident[];
  next: string | null;
}

export interface Listing<T> {
  items: T[];
  truncated: boolean;
}

export interface IncidentQuery {
  host?: string;
  openOnly?: boolean;
}

export type FollowStart = 'head' | 'beginning' | { cursor: string };

export type Target =
  | { kind: 'unix'; socket: string }
  | {
      kind: 'remote';
      address: string;
      serverName: string;
      hostId: string;
      tenant: string;
      hubPin: string;
      fingerprint: string;
    };

export interface ClientOptions {
  limits?: Partial<Limits>;
}

export interface RemoteOptions {
  address: string;
  serverName: string;
  identity: Identity;
}

export declare class Follower {
  private constructor();
  readonly cursor: string;
  readonly intervalMs: number;
  poll(options?: { signal?: AbortSignal }): Promise<Incident[] | null>;
  changes(options?: { signal?: AbortSignal }): AsyncGenerator<Incident[], void, undefined>;
}

export declare class Client {
  private constructor();
  static unix(socket: string, tenant: string, options?: ClientOptions): Client;
  static remote(remote: RemoteOptions, options?: ClientOptions): Client;
  static remoteFromFile(
    address: string,
    serverName: string,
    identityPath: string,
    options?: ClientOptions,
  ): Promise<Client>;
  withTenant(tenant: string): Client;
  withLimits(limits: Partial<Limits>): Client;
  readonly limits: Readonly<Limits>;
  readonly tenant: string | null;
  readonly credentialTenant: string | null;
  readonly target: Target;
  toJSON(): { target: Target; tenant: string | null; limits: Readonly<Limits> };
  status(): Promise<HubStatus>;
  tenants(): Promise<string[]>;
  hostsPage(after?: string | null): Promise<HostPage>;
  hosts(): Promise<Listing<Host>>;
  host(id: string): Promise<Host | null>;
  hostStatus(id: string): Promise<HostStatus | null>;
  incidentsPage(query?: IncidentQuery, before?: string | null): Promise<IncidentPage>;
  incidents(query?: IncidentQuery): Promise<Listing<Incident>>;
  incident(host: string, id: string): Promise<Incident | null>;
  caseFile(host: string, id: string): Promise<CaseFile | null>;
  follow(query?: IncidentQuery, start?: FollowStart): Follower;
}
