// The renderer's dual-format files (a plain script that also sets module.exports) are CommonJS modules to tsc, so
// their names don't reach the page's other scripts. Each line repeats one file's module.exports as page globals.
declare const { LEVELS, alertOf, badgeOf, muteOn }: typeof import('../renderer/alerts');
declare const { BETH }: typeof import('../renderer/beth');
declare const { clockOf, beatFrom }: typeof import('../renderer/clock');
declare const { tickSamples, notesHeard, renderNotes, bounceDue, routeStrip, takePlace, punchEnds, passesOf, pfOffset, fileRate, playable, dropStart, levelAt, levelPoints, SEAM, PIECES, trimmed, clipEdit, editStep, stepSent, remapPart, COMP, swipeComp, sourceAt, filesOf, sameLanes }: typeof import('../renderer/jam-pass');
declare const { ringPut, ringRead, clipAlign, wav16 }: typeof import('../renderer/clip-ring');
// (highlight.js's Highlight shadows the DOM's CSS Highlight at runtime; tsc keeps the DOM's: chat.js casts its one use)
declare const { MSG_FILE_MAX, MSG_SEC_MAX, MSG_KINDS, msgSoundError, msgSoundKind }: typeof import('../renderer/msg-sound');
declare const { comboOf, globalOk, MAC_TAKEN, comboText, fuzzy, rank, midiEvent, midiAction, midiText }: typeof import('../renderer/keys');
declare const { INTERFACE, GUITARS, BUFFERS, WASAPI, VIRTUAL, dawLowLatency, isLoopback, dawSource, loopbackPair, DAWS, dawsIn, dawOut, cableEnd, dawHear, clickDelay, asioFor, nativeFor, outputMatch, wasapiShared, hintToSend, hintAction, nativeTypes, openArgs, checkNames, guarded, openOrder, openNative, openError }: typeof import('../renderer/native-pick');
declare const { encodeMp3, HUFF }: typeof import('../renderer/mp3');
declare const { SCENES_MAX, PRESETS_MAX, SCENES_CHARS, PRESETS_CHARS, GONE_MAX, UUID, inputOf, sceneOf, presetOf, scenesFrom, presetsFrom, goneFrom, goneUnion, listUnion, sceneInputs, mixSig, presetFrom, lowOf, presetFits, deviceFor, recallScene, presetOnto }: typeof import('../renderer/presets');
declare const { mungeOpus, QUALITY, micRate, struggling }: typeof import('../renderer/sdp');
declare const { parseMid, writeMid, SMF_PPQ, SMF_MAX, SMF_NOTES }: typeof import('../renderer/smf');
declare const { SYNC_KEYS, SYNC_PREFIXES, SYNC_MAX, SYNC_PREFIX_MAX, isSynced, roomsUnion, syncHash, isSecret, sealedOf, syncKey, sealValue, openValue }: typeof import('../renderer/sync');
// top-level names of those files that aren't exported but other page scripts use
declare function uhoh(ctx: BaseAudioContext, t: number, out?: AudioNode): void; // msg-sound.js
declare const brandWords: (s: unknown) => string[], plainName: (label: unknown) => string; // native-pick.js

// AudioWorkletGlobalScope (protect, app-audio, noise-gate, clip-ring, jam-rec, riff-rec): TypeScript ships no lib for it
declare class AudioWorkletProcessor { readonly port: MessagePort; constructor(options?: any); }
declare function registerProcessor(name: string, processor: new (options?: any) => AudioWorkletProcessor): void;
declare const sampleRate: number;
declare const currentFrame: number;

// the dual-format files' `typeof module` guard; the preload's bridge (preload.js), absent on the web
declare var module: any;
interface Window { pingFloyd?: any; }
// Chrome's AudioContext output device and its error event (not in TypeScript's DOM types yet)
interface AudioContext { setSinkId(sinkId: string | { type: 'none' }): Promise<void>; onerror: ((ev: Event) => any) | null; }
// Every element this page queries is an HTML element: querySelector()'s and .children' Element gets these HTMLElement
// members, instead of a cast at each of many uses
interface Element { readonly dataset: DOMStringMap; hidden: boolean; click(): void; focus(options?: FocusOptions): void; blur(): void;
  setAttribute(qualifiedName: string, value: string | number | boolean): void; } // the DOM makes it a string
