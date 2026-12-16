// The page's own globals come from its scripts themselves: scripts/typecheck.js checks a copy of renderer/ where the
// dual-format files' `module.exports = {…}` line is blanked, so they are plain scripts as in the browser.

// AudioWorkletGlobalScope (protect, app-audio, noise-gate, clip-ring, jam-rec, riff-rec): TypeScript ships no lib for it
declare class AudioWorkletProcessor { readonly port: MessagePort; constructor(options?: any); }
declare function registerProcessor(name: string, processor: new (options?: any) => AudioWorkletProcessor): void;
declare const sampleRate: number;
declare const currentFrame: number;


// the dual-format files' `typeof module` guard; the preload's bridge (preload.js), absent on the web
declare var module: any;
interface Window { pingFloyd?: any; }
// shared/rules.ts, built into the page's rules.js (build/rules.js)
declare const rules: any;
// Chrome's AudioContext output device and its error event (not in TypeScript's DOM types yet)
interface AudioContext { readonly sinkId: string | { type: 'none' }; setSinkId(sinkId: string | { type: 'none' }): Promise<void>; onerror: ((ev: Event) => any) | null; }
// Every element this page queries is an HTML element: querySelector()'s and .children' Element gets these HTMLElement
// members, instead of a cast at each of many uses
interface Element { readonly dataset: DOMStringMap; hidden: boolean | string; click(): void; focus(options?: FocusOptions): void; blur(): void;
  setAttribute(qualifiedName: string, value: string | number | boolean): void; } // the DOM makes it a string

// the module names theme.js (a classic script: it runs before the first paint) and the leaf modules (ui.js, composer.js:
// Node requires them) read: on globalThis (the bridge)
declare var $: any, mixWin: any, jamWin: any, restyleNames: any, jam: any, paintRuler: any, el: any, iconOf: any, fillSlider: any, setIcon: any, openMenu: any;
// connect() returns the node it connected to (the DOM types say AudioNode): `src.connect(new AnalyserNode(…))` is that analyser
interface AudioNode { connect<T extends AudioNode>(destinationNode: T, output?: number, input?: number): T; }
