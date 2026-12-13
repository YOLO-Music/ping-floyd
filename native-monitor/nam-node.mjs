// The vendored NAM AudioWorklet processor (renderer/vendor/nam) driven from plain Node: same wasm, same code, no Web Audio.
// A 3-line AudioWorkletGlobalScope shim (AudioWorkletProcessor, registerProcessor, sampleRate) is all it needs.
import { readFileSync } from 'node:fs';

const VENDOR = new URL('../renderer/vendor/nam/', import.meta.url);
let Processor;

export async function createNam(rate = 48000) {
  if (!Processor) {
    globalThis.sampleRate = rate; // shortcut: one rate per process (the worklet reads the global), fine for a helper at 48 kHz
    globalThis.AudioWorkletProcessor = class { constructor() { this.port = { postMessage: (m) => this.port.reply?.(m) }; } };
    globalThis.registerProcessor = (_name, cls) => { Processor = cls; };
    await import(new URL('nam-worklet.js', VENDOR));
  }
  const p = new Processor();
  let id = 0;
  const request = (msg) => new Promise((resolve, reject) => {
    p.port.reply = (r) => (r.ok ? resolve(r.modelInfo) : reject(new Error(r.error)));
    p.handleRequest({ ...msg, requestId: ++id });
  });
  await request({ type: 'init', wasmBytes: readFileSync(new URL('nam-engine.wasm', VENDOR)) });
  const params = { inputGain: new Float32Array([1]), outputGain: new Float32Array([1]) };
  const inp = [[null]];
  const out = [[null]];
  return {
    load: (json, slimSize = -1) => request({ type: 'load-model', json, slimSize }),
    params,
    // mono Float32Array in -> out, any length (128-frame quanta, the worklet's maximum)
    process(input, output) {
      for (let i = 0; i < input.length; i += 128) {
        inp[0][0] = input.subarray(i, i + 128);
        out[0][0] = output.subarray(i, i + 128);
        p.process(inp, out, params);
      }
    },
    destroy: () => request({ type: 'destroy' }),
  };
}

// Cab IR as a direct-form FIR. shortcut: O(taps) per sample (0.13 ms per 128 frames at 2048 taps here),
// upgrade to a uniformly partitioned FFT convolver if longer IRs are needed.
export function createCab(ir, taps = 2048) {
  const h = ir.subarray(0, taps).slice().reverse();
  const hist = new Float32Array(h.length - 1 + 4096);
  let hn = h.length - 1; // samples of history kept
  return (input, output) => {
    const n = input.length;
    hist.copyWithin(0, hn - (h.length - 1), hn);
    hn = h.length - 1;
    hist.set(input, hn);
    for (let i = 0; i < n; i++) {
      let s = 0;
      for (let k = 0, j = i; k < h.length; k++, j++) s += h[k] * hist[j];
      output[i] = s;
    }
    hn += n;
  };
}

// Mono float samples of a PCM 16/24/32-bit or float WAV (first channel).
export function readWav(buf) {
  let off = 12, fmt, data;
  while (off + 8 <= buf.length) {
    const id = buf.toString('ascii', off, off + 4), size = buf.readUInt32LE(off + 4);
    if (id === 'fmt ') fmt = { tag: buf.readUInt16LE(off + 8), ch: buf.readUInt16LE(off + 10), rate: buf.readUInt32LE(off + 12), bits: buf.readUInt16LE(off + 22) };
    if (id === 'data') data = buf.subarray(off + 8, off + 8 + size);
    off += 8 + size + (size & 1);
  }
  const bytes = fmt.bits / 8, n = Math.floor(data.length / bytes / fmt.ch), x = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    const o = i * bytes * fmt.ch;
    x[i] = fmt.tag === 3 ? data.readFloatLE(o) : bytes === 2 ? data.readInt16LE(o) / 32768 : bytes === 3 ? data.readIntLE(o, 3) / 8388608 : data.readInt32LE(o) / 2147483648;
  }
  return { rate: fmt.rate, samples: x };
}
