// Mixer scenes (the whole mix) and strip presets (one strip's processing): what they keep, the checks for anything read
// back from storage or an account (untrusted: known keys only, numbers clamped, lengths and counts capped), and how a
// recall maps them onto this computer. The page (scenes.ts), server/accounts.ts and presets.test.js share this one copy:
// strict TypeScript (S6, #505) that the page (Vite), the room server (wrangler's esbuild) and Node (type stripping) all
// import as it is, so it imports nothing, types included (none of the page's may reach the server's check). Plug-in
// states never live here: on desktop main keeps a scene's racks in userData/presets/<id>.json (native-host.js), referred
// to by each strip's key.
const SCENES_MAX = 12,
  PRESETS_MAX = 24,
  SCENE_INPUTS = 24;
const SCENES_CHARS = 12288,
  PRESETS_CHARS = 6144; // localStorage.scenes / stripPresets as JSON: they sync inside an account's 64 KB
const GONE_MAX = 100; // localStorage.presetsGone: the ids deleted on any device (synced), so a sync never brings one back
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
// An input's saved fields (mixer.js) and their kinds: a number is a string's most characters, [lo, hi] a number range,
// a list of strings the values allowed, true a boolean. Listen and Solo are never kept (Hear on speakers would feed back).
const NS = ['off', 'standard', 'strong'];
type Kind = number | [number, number] | string[] | true;
const INPUT = {
  id: 200,
  label: 200,
  app: 200,
  name: 24,
  color: 12,
  type: ['guitar'],
  key: 64,
  gain: [0, 8],
  channel: [0, 63],
  threshold: [-100, 0],
  trim: [-24, 24],
  pan: [-1, 1],
  ns: NS,
  nsMusic: NS,
  muted: true,
  send: true,
  music: true,
  gate: true,
  agc: true,
  recordDry: true,
  vocal: true
} satisfies Record<string, Kind>;
const NATIVE = { type: 40, device: 200, output: 200, buffer: [64, 256], shared: true } satisfies Record<string, Kind>;
type Eq = { low: number; mid: number; freq: number; high: number; hp: number };
// An input as kept (INPUT's fields, cleaned); a live input (Live: mix.ts's Input) has more
type Saved = {
  id?: string;
  label?: string;
  app?: string;
  name?: string;
  color?: string;
  type?: string;
  key?: string;
  gain?: number;
  channel?: number | null;
  threshold?: number;
  trim?: number;
  pan?: number;
  ns?: string;
  nsMusic?: string;
  muted?: boolean;
  send?: boolean;
  music?: boolean;
  gate?: boolean;
  agc?: boolean;
  recordDry?: boolean;
  vocal?: boolean;
  native?: { type?: string; device?: string; output?: string; buffer?: number; shared?: boolean };
  eq?: Eq;
};
type Loose = Record<string, any>; // untrusted JSON (or a live input): each field is checked before it's kept
type Live = Loose;
type Scene = { id: string; name: string; at: number; inputs: Saved[]; protect?: boolean };
type Preset = { id: string; name: string; at: number; strip: Saved };
type Mic = { deviceId: string; label: string };
type Recalled = Saved & { id: string; gain: number; muted: boolean }; // a scene's input for this computer
// A strip preset keeps the processing, never the source (device, app, channel, interface); gain, pan, name and color only when asked
const PROCESSING = ['type', 'vocal', 'music', 'trim', 'ns', 'nsMusic', 'gate', 'threshold', 'agc', 'eq', 'recordDry'];
const LOOKS = ['gain', 'pan', 'name', 'color']; // where it sits in the mix (fader, pan) goes with the looks: a Vocal preset doesn't move your guitar

const isObj = (o: unknown): o is Loose => !!o && typeof o === 'object' && !Array.isArray(o);
// A browser strip's built-in EQ (rtc.js eqNodes): the bands of pf-host's built-in EQ in dB (a low shelf, a mid peak at
// `freq` Hz, a high shelf; ±12 in half-dB steps) and a high-pass (hp: 0 is off, 80 or 120 Hz). undefined: not an object.
// eqOn: any band off flat (a flat EQ passes the sound as is: a lone mic stays direct, a scene doesn't keep it)
const EQ_HP = [0, 80, 120];
function eqOf(e: unknown): Eq | undefined {
  if (!isObj(e)) return undefined;
  const db = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(12, Math.max(-12, Math.round(v * 2) / 2)) : 0);
  const freq = typeof e.freq === 'number' && Number.isFinite(e.freq) ? Math.min(10000, Math.max(40, Math.round(e.freq))) : 1000;
  return { low: db(e.low), mid: db(e.mid), freq, high: db(e.high), hp: EQ_HP.includes(e.hp) ? e.hp : 0 };
}
const eqOn = (e: unknown) => isObj(e) && !!(e.low || e.mid || e.high || e.hp);
const isRange = (kind: Kind): kind is [number, number] => Array.isArray(kind) && typeof kind[0] === 'number';
function cleanFields(o: Loose, schema: Record<string, Kind>): Loose {
  const out: Loose = {};
  for (const [k, kind] of Object.entries(schema)) {
    const v = o[k];
    if (kind === true) {
      if (typeof v === 'boolean') out[k] = v;
    } else if (typeof kind === 'number') {
      if (typeof v === 'string') out[k] = v.slice(0, kind);
    } else if (!isRange(kind)) {
      if (kind.includes(v)) out[k] = v;
    } else if (v === null && k === 'channel')
      out[k] = null; // null: In 1 + 2
    else if (typeof v === 'number' && Number.isFinite(v)) out[k] = Math.min(kind[1], Math.max(kind[0], k === 'channel' || k === 'buffer' ? Math.round(v) : v));
  }
  return out;
}
function inputOf(i: unknown): Saved | null {
  if (!isObj(i)) return null;
  const out: Saved = cleanFields(i, INPUT);
  if (out.key && !/^[\w-]{1,64}$/.test(out.key)) delete out.key; // a rack key (native-host.js RACK_KEY)
  if (out.type && isObj(i.native)) out.native = cleanFields(i.native, NATIVE);
  const eq = eqOf(i.eq);
  if (eqOn(eq)) out.eq = eq;
  return out;
}
const sceneName = (s: unknown) => (typeof s === 'string' ? s.trim().slice(0, 40) : '');
const sceneAt = (t: unknown) => (typeof t === 'number' && Number.isFinite(t) ? Math.max(0, Math.round(t)) : 0);
function sceneOf(s: unknown): Scene | null {
  if (!isObj(s) || !UUID.test(s.id) || !sceneName(s.name) || !Array.isArray(s.inputs)) return null;
  const inputs = s.inputs
    .slice(0, SCENE_INPUTS)
    .map(inputOf)
    .filter((x: Saved | null) => !!x);
  return inputs.length ? { id: s.id, name: sceneName(s.name), at: sceneAt(s.at), inputs, ...(typeof s.protect === 'boolean' && { protect: s.protect }) } : null;
}
function presetOf(p: unknown): Preset | null {
  if (!isObj(p) || !UUID.test(p.id) || !sceneName(p.name)) return null;
  const s = inputOf(p.strip);
  if (!s) return null;
  return { id: p.id, name: sceneName(p.name), at: sceneAt(p.at), strip: presetStrip(s, true) };
}
// localStorage.scenes / stripPresets (or an account's copy) → the good ones, ids unique, capped
function savedList<T extends { id: string }>(text: string | null | undefined, check: (x: unknown) => T | null, max: number): T[] {
  let a: unknown;
  try {
    a = JSON.parse(text ?? '[]');
  } catch {
    return [];
  }
  if (!Array.isArray(a)) return [];
  const seen = new Set<string>();
  return a
    .map(check)
    .filter((x): x is T => !!x && !seen.has(x.id) && !!seen.add(x.id))
    .slice(0, max);
}
type Text = string | null | undefined; // localStorage's or an account's JSON, maybe none
const scenesFrom = (text: Text) => savedList(text, sceneOf, SCENES_MAX);
const presetsFrom = (text: Text) => savedList(text, presetOf, PRESETS_MAX);
const goneFrom = (text: Text) => [...new Set(savedList(text, (id) => (typeof id === 'string' && UUID.test(id) ? { id } : null), GONE_MAX).map((x) => x.id))];
// Two devices' tombstones (this device's first: its own deletions are the newest it knows), as JSON
const goneUnion = (remote: Text, local: Text) => JSON.stringify([...new Set([...goneFrom(local), ...goneFrom(remote)])].slice(0, GONE_MAX));
// The account's scenes (or presets: kind 'stripPresets') and this device's, united so a sync never loses one: the
// account's first, then this device's that it lacks, minus the deleted ids (gone), within the caps; as JSON
function listUnion(remote: Text, local: Text, kind: string, gone: string[] = []) {
  const [from, max, chars] = kind === 'scenes' ? [scenesFrom, SCENES_MAX, SCENES_CHARS] : [presetsFrom, PRESETS_MAX, PRESETS_CHARS];
  const all: (Scene | Preset)[] = from(remote);
  for (const x of from(local)) if (!all.some((y) => y.id === x.id)) all.push(x);
  const list = all.filter((x) => !gone.includes(x.id)).slice(0, max);
  while (list.length && JSON.stringify(list).length > chars) list.pop();
  return JSON.stringify(list);
}

// What a scene keeps of the live inputs (the key: its rack in main's copy) and a fingerprint without the keys: the same
// mix as a saved scene, so a recall over it loses nothing
const sceneInputs = (inputs: Live[]) =>
  inputs
    .slice(0, SCENE_INPUTS)
    .map(inputOf)
    .filter((x) => !!x);
const mixSig = (inputs: Live[], protect: boolean | undefined) => JSON.stringify([sceneInputs(inputs).map(({ key, ...x }) => x), !!protect]);
// A strip preset from a live input: its processing (a Low latency one's rack key too), and its looks (fader, name,
// color, and its pan) when asked
function presetStrip(s: Saved, looks: boolean): Saved {
  const out: Saved = Object.fromEntries(Object.entries(s).filter(([k]) => PROCESSING.includes(k) || (looks && LOOKS.includes(k))));
  if (s.type && s.key) out.key = s.key;
  return out;
}
const presetFrom = (input: Live, looks: boolean) => presetStrip(inputOf(input) ?? {}, looks);
const lowOf = (preset: Pick<Preset, 'strip'>) => preset.strip.type === 'guitar'; // a Low latency preset: its rack goes only onto a Low latency strip
const presetFits = (preset: Pick<Preset, 'strip'>, input: Live) => lowOf(preset) === (input.type === 'guitar') && !input.app;

// A saved device on this computer: by its id, else by its name (another port or computer), else the saved id (the
// mixer's own missing-device path: rtc.getMic falls back to the default mic and says so)
function deviceFor(input: Saved, mics: Mic[]): string {
  if (!input.id || mics.some((d) => d.deviceId === input.id)) return input.id ?? '';
  return mics.find((d) => input.label && d.label === input.label)?.deviceId ?? input.id;
}
// A scene's inputs for this computer: devices mapped, each Low latency strip's rack key a fresh one (newKey) with the pairs to
// copy (racks: [[saved key, new key]]), and what had to be left out: Low latency where there is no pf-host (lowOk), app
// strips where they can't be captured (appsOk)
function recallScene(scene: Scene, { mics = [], lowOk = false, appsOk = false, newKey }: { mics?: Mic[]; lowOk?: boolean; appsOk?: boolean; newKey: () => string }) {
  const inputs: Recalled[] = [],
    racks: [string, string][] = [],
    skipped: string[] = [];
  for (const saved of scene.inputs) {
    if ((saved.type && !lowOk) || (saved.app && !appsOk)) {
      skipped.push(saved.name || saved.app || saved.native?.device || saved.label || 'Input');
      continue;
    }
    const { key, ...rest } = saved; // a strip with Low latency off gets no key (none of the live strips' can repeat)
    const input: Recalled = { ...rest, id: deviceFor(saved, mics), gain: saved.gain ?? 1, muted: !!saved.muted };
    if (saved.type) {
      input.key = newKey();
      if (key) racks.push([key, input.key]);
    }
    inputs.push(input);
  }
  return { inputs, racks, skipped };
}
// A strip preset onto a live input: the input's source stays, the preset's processing replaces its own (and its looks
// when the preset has them). A Low latency rack gets a fresh key; route: the old key, whose channels the rack keeps.
function presetOnto(input: Live, preset: Pick<Preset, 'strip'>, newKey: () => string): { input: Live; racks: [string, string, string?][] } | null {
  if (!presetFits(preset, input)) return null;
  const { key, ...strip } = preset.strip;
  // a preset with looks (its fader) puts the strip where it sat: no pan saved means centre, so the strip's own pan goes too
  const out: Live = Object.fromEntries(Object.entries(input).filter(([k]) => !PROCESSING.includes(k) && !(k in strip) && !(k === 'pan' && 'gain' in strip)));
  Object.assign(out, strip);
  if (key) out.key = newKey(); // a voice strip keeps its own (a strip made Voice finds its rack when made Low latency again)
  return { input: out, racks: key ? [[key, out.key, input.key]] : [] };
}

export type { Eq, Saved, Scene, Preset };
export {
  eqOf,
  eqOn,
  scenesFrom,
  presetsFrom,
  SCENES_CHARS,
  PRESETS_CHARS,
  sceneInputs,
  SCENES_MAX,
  mixSig,
  recallScene,
  presetFits,
  PRESETS_MAX,
  presetFrom,
  presetOnto,
  goneFrom,
  GONE_MAX,
  lowOf,
  goneUnion,
  listUnion,
  UUID,
  inputOf,
  sceneOf,
  presetOf,
  deviceFor
};
