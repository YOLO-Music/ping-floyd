/// <reference types="@cloudflare/workers-types" />
// The Worker's bindings (wrangler.toml), vars (tests, dashboard) and secrets (wrangler secret put), as the code reads them.
// Every var and secret is optional: a missing one turns its feature off or falls back to a default.
declare namespace Cloudflare {
  interface Env {
    ROOMS: DurableObjectNamespace<import('./worker').Room>;
    ACCOUNTS: DurableObjectNamespace<import('./accounts').Accounts>;
    // secrets
    TURN_KEY_ID?: string;
    TURN_KEY_API_TOKEN?: string;
    KLIPY_API_KEY?: string;
    GOOGLE_CLIENT_ID?: string;
    GOOGLE_CLIENT_SECRET?: string;
    DRIVE_KEY?: string;
    DISCORD_CLIENT_ID?: string;
    DISCORD_CLIENT_SECRET?: string;
    ALLOWED_DISCORD?: string; // a private server: allowed Discord usernames, comma-separated (accounts.ts isPrivate)
    // vars: tests and fakes point these elsewhere or shrink the limits
    ACCOUNT_CALLS?: string;
    ACCOUNTS_WORKER?: string; // the Worker whose Accounts object this uses (wrangler.next.toml): Discord sign-in on without keys here
    ACCOUNTS_TEST?: string;
    ADDR_WRITES?: string;
    RENAME_ROWS?: string; // tests: the room's rows a day that renames may rewrite (#667)
    BUSY_CACHE_MS?: string;
    CHAT_KEEP?: string;
    CHAT_FILE_MS?: string; // tests: how long a chat file stays stored (#642)
    DISCORD_API?: string;
    DISCORD_AUTH?: string;
    DISCORD_REDIRECT?: string;
    DRIVE_REDIRECT?: string;
    FAILS_KEEP_MS?: string;
    GOOGLE_API?: string;
    GOOGLE_TOKEN?: string;
    JAM_ACCOUNT_MAX?: string;
    JAM_ADDR_DAY?: string;
    JAM_ADDR_HELD?: string;
    JAM_DRIVE_MAX?: string;
    JAM_DRIVE_TICKET_MS?: string;
    JAM_ROOM_MAX?: string;
    JOIN_LIMIT?: string;
    JOIN_WAIT_MS?: string;
    KLIPY_API?: string;
    LINK_MS?: string; // tests: how long an invite link works (#545)
    PRIVATE_SERVER?: string; // "1": private even with no ALLOWED_DISCORD names (nobody gets in then)
    MYINSTANTS?: string;
    PREVIEW_API?: string;
    OFFLINE_MAX?: string;
    PEEK_SCAN?: string;
    ROOM_IDLE_MS?: string;
    ROOMS_MADE?: string;
    SIGNUPS_ALL?: string;
    SWEEP_ODDS?: string;
    SYNC_WRITES_ACCOUNT?: string;
    SYNC_WRITES_ALL?: string;
    DM_READS?: string;
    TURN_API?: string;
    WRITES_DAY_MS?: string;
  }
}

declare module '*.wasm' {
  const wasm: WebAssembly.Module;
  export default wasm;
}

type Times = Map<string | number, number[]>; // rules.js limited: each key's recent times
// What a client sent (a room message, an account request's body): each field must be checked before use
type Untrusted = Record<string, unknown>;

// Stored values and fetched JSON come back loosely typed (any), as in the JavaScript this was: workers-types says unknown.
interface DurableObjectStorage {
  get(key: string, options?: DurableObjectGetOptions): Promise<any>;
  list(options?: DurableObjectListOptions): Promise<Map<string, any>>;
}
interface Body {
  json(): Promise<any>;
}
