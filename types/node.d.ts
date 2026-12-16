// main.js: Windows-only optional dependency (absent on Mac), so tsc may not find it
declare module 'loopback-capture';

// desktop/host.ts's ws (only server/ has @types/ws): what the Host uses of it
declare module 'ws' {
  import type { EventEmitter } from 'events';
  import type { Server } from 'http';
  export class WebSocket extends EventEmitter {
    readyState: number;
    send(data: string): void;
    close(): void;
    terminate(): void;
  }
  export class WebSocketServer extends EventEmitter {
    constructor(o: { server: Server; maxPayload: number; verifyClient: (info: { origin?: string }) => boolean });
    clients: Set<WebSocket>;
    close(): void;
  }
}
