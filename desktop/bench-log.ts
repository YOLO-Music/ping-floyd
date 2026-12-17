// --bench-log <file> (main.ts): the lines the rewrite's tools/bench waits for (rewrite-adr.md ADR-004), as Next writes
// them: one per event, `<name> unix_ms=<Unix epoch ms>`. The page says the key; any other value writes nothing.
const BENCH_EVENTS: Record<string, string> = { interactive: 'first interactive frame', joined: 'joined', 'in-call': 'in-call' };

const benchLine = (event: unknown, ms: number): string | null => (typeof event === 'string' && Object.hasOwn(BENCH_EVENTS, event) ? `${BENCH_EVENTS[event]} unix_ms=${ms}\n` : null);

export { BENCH_EVENTS, benchLine };
