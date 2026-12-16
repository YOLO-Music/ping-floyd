// MPEG-1 Layer III (MP3) encoder for the jam room's Export: CBR, long blocks, L/R or M/S stereo, 44.1/48 kHz.
// encodeMp3(channels: Float32Array[1|2], sampleRate, kbps = 128|192|256|320, onProgress?) → Uint8Array, a whole .mp3 (an
// Info header frame, so players show the duration, then the audio frames). Pure: no DOM, runs in a Worker. Input: any
// finite samples, full scale ±1; NaN/Infinity count as 0, and a peak over 1 is normalized to 1 (the caller's arrays untouched).
// Written from the format's public description (ISO/IEC 11172-3: header, side info, polyphase analysis filterbank, MDCT,
// alias butterflies, nonuniform quantizer, Huffman coding, bit reservoir). No LAME/shine/lamejs (LGPL) source was consulted.
// shortcut: long blocks only, so sharp attacks smear a little (pre-echo); upgrade: block switching (short blocks) if attacks sound soft.
// shortcut: no psychoacoustic model: one quantizer step for every band (flat noise, the best SNR; quiet treble
// bands go to zero first); upgrade:
// per-band scalefactors from a masking estimate if 128 kbps sounds rough.

// Huffman code tables of ISO/IEC 11172-3 Annex B (facts of the format): per table, base-36 (code << 5 | length) for entry
// x*xlen+y (count1 tables 32 and 33: entry v*8+w*4+x*2+y). Transcribed by a script that walked the decoding trees of the
// public-domain PDMP3 decoder (Unlicense); each is a complete prefix code. Tables 17-23 reuse 16 and 25-31 reuse 24.
const HUFF: Record<number, string> = {
  1: 'x z y 3',
  2: 'x 1v 12 2r z 11 2t 1x 6',
  3: '2q 1u 12 z y 11 2t 1x 6',
  5: 'x 1v 5i 4n 2r z 3q 3r 6e 4m 6f 14 5j 12 13 8',
  6: '6b 2r 4l 13 5f 1u 2s 1x 4k 3o 3p 12 2u 2t 1y 7',
  7: 'x 1v 92 h4 eg 95 2r 2s 6e 93 4n 2w 9y 3p br fc 7c 3t av 9z g8 dl a1 21 6f 5j 88 cp 2x 16 5k 3s 4p 2y 22 a',
  8: '2q 3n 5i g8 aw 4p 4j y 1w eg 88 2w 6e 2s 4m co 6g 2x h4 fc dk bt 95 3u bs 4n 7c a1 4q 16 ax 3s 3t 15 17 b',
  9: '6b 4j 85 cm dk 6h 5f 3n 4k 4l 5i 6g 6c 5g 79 7a 7b 4o di 5h 86 93 4n 14 9z 6e 87 5j 3s 15 co 3r 5k 20 5l 9',
  10: 'x 1v 92 ko vd qx ax fe 2r 2s 7a av g8 ix aw 6g 9y 86 dj iw sp zu h5 5l cn br js uh 156 kq g9 6i i0 h4 tl 162 oa ju 8a 2y rt jt 10q ne iz i3 4q 2z co bs 95 a2 ei 5m 4r 17 89 7c 6h 7e 3u 3v 23 b',
  11: '2q 3n 91 lj ug tl iw dl 4j 2r 3o 92 so fc 9z 94 9x 6d bq g7 qw rt i0 4o mf 9y h3 1gp o8 ga aw 4p vc tk rs 1ft qx ei 6h 4q p4 nc sp h6 fe dn 7e cr co av 87 bs cp 8a 3u 16 a0 3r 5k 5l 5m 2y 22 a',
  12: '84 5f ed tj 10o yx y1 nd 6b 4j 5g 85 kn ef nc a0 f9 6c 9x cm iv qw 93 6g fa 91 di au g7 p4 co 4o sn bq jr h3 g8 eg 88 4p zs fb rs q0 fc bt 3s 21 o8 av 9z dk 94 6h 3t 16 o9 aw 7c ax 5l 2x 15 a',
  13: 'x 4k cm iv ug 19l 155 1re 11l 1ai 1or 1aj 1nw 13g 12l h9 2r 3o au h3 rs nc 13d tl rt ll sq lm rv vg jw cs di bq kn w8 1gp 17t 1wq 1m2 q1 zu qy zv ob to 11p el jr hz x4 1ih 1e1 1yi 1t6 1l6 12i 1vv 1e3 x7 nf rw ml ct vc ef 1hl 1ex 2ei 1uy 2tn 297 1ca 1t7 1d7 10s 170 1bh kt lq 1ft o8 18p 2dm 1vu 1qi 2az 22z 1wr 1fv 1yk q3 1u5 17x 10u fi 161 149 1xm 1u2 2uj 2bv 28b 1yj 1pn 224 1rg 18s 1gt y5 we dq 1sa uh 1e2 2cr 2a3 23v 298 28c 24s 1t8 1wt 1m5 19p 13i 12o 11s 12h i0 qx 13e 1d6 1xn 1sb 25o 1xo 1ik 158 1cd x9 r2 i7 en 1be mh 10q x6 13f 1gr 1cb 20d 1n0 1vx 1f1 1ce xa ge z4 a7 ve tm ru 1ez 11n 218 1sc 1zh 164 1fx 1da j1 jy nj y8 k1 1bf mi kq y3 1qk 1ho 19o wc 1d9 nh ul ku of cv 8f 6o uj sr p7 z0 17w 1v1 r0 1al 172 zy 1an pb gf fk 8g 4w 14c iz uk 1l9 1e5 18t 17y 14e ry ha b2 dr 9c 6n 5s 34 171 ks i4 z1 wd vh 1bj j2 em kx bz 9b 5r 1d 40 28 ek do fh oe mm i6 q7 a6 fj b3 eo 7k 1f 1e j 1c',
  15: '6b as g5 1bb 15z 1vs 32h 2o9 27d 31m 2oa 2y3 2nf 20b 30s 1kd bo 4j ed o6 153 w7 1ig 19k 11k 1qh 1ah 222 1m2 10q 1gr wb h1 f9 dh li 10n uf 1go 16w zs 1l5 18p 1xm 1je 1zf 1e3 tn py p2 me 12f yv 1k8 1d4 2ax 1vt 1gp 2ay 1sa 1ca 1uz 18r q3 1af jq 11j zr 1ns 1ew 2cp 1yh 1s9 1ex 27e 1pm 17u 1mz 157 ob 1wo x3 vb 1mw 1fs 1ag 295 1u1 1jd 16x 1yi 1ka 28b 1jf zv y4 33d sn 1hk 1e0 18o 2a1 1xl 1m1 1d5 25m 1re 19m 1t7 19n 1qk r0 2p5 1bc 17s 2bt 26h 1ux 1mx 30q 296 1t6 1e2 11m 1l7 13f iz mk 289 12g 10o 1wp 1t5 1k9 1e1 2a2 1wq 1my 162 1nv 16z 1bg wc i4 1rd ug 1nt 1hl 1ft 17t 26i 1vu 1nu 2mj 1rf 1cb y3 z0 ks do 2p6 1bd 19l 161 28a 216 1fu 1ey 16y 1sb 1ez 10r kr oc 1jh 8c 24q 11l zt x5 1qi 1l6 1ai 12i 1qj 1d7 11n mj q4 gc a4 a5 2x7 1oq qx 1d6 18q 156 1u3 1m3 17v yz ln ej jw bw ct 6l 297 13e yy y2 ui 1kb 1aj 14b rv 1ak p8 h8 cs 7g 8d 31 31o 1hn 1fv 1bf 163 12j sr jv x8 lo fg b0 dp 99 24 19 1rg x7 uj qz p7 i3 ff ng j0 ek 98 5o 7h 5p 25 d',
  16: 'x 4k cm 13c 1u1 1k9 2q2 2ay 497 3or 3ez 5zg 5kc 4to 9al fd 2r 3o au hz vc 1jd 1bd 161 222 1uy 1oq 2y3 4z0 2nf 54c 88 di bq kn y0 1nt 1ft 2ju 28a 3zf 1sa 357 2wb 2q3 564 53g eh 148 iv yw 1pl 1l5 2tm 2ga 25m 3wr 3gr 68c 58s 4x8 9kd 90t ne 1ux w8 1op 1m1 2ui 2i2 4ff 423 3u3 6j0 630 5l8 9rh 9fx 8y5 89 1mx qw 1gp 1e1 2iy 4kr 4a3 6jw 3ij 698 5qk 9vx 9l9 9cd azy ei 2qy 1c9 1ah 2h6 4jv 4ej 3yj 3aj 6cs 618 5n0 5d8 9il 91p hny 96 2fe 16x 296 26i 42z 3vv 3nv 6gc 64s a25 9t9 971 9e5 lyn lu7 7e 23u 22y 20a 3xn 3uz 3jf 6fg 65o ajx 9wt 9ot 9gt hym hm6 hhq 6i 3t7 1vu 1t6 3hn 38r 6bw 624 aj1 a19 9ql 9hp i5q 8vh hji 8p9 a3 3fv 36z 1nu 33f 63w 5rg 5nw 5f0 9pp icu i7i hse lv3 lsf aum 3u 60c 2yz 2x7 2uj 5m4 5ik 9sd ifi iby i6m hta hla hfy 5il ary 5n 4zw 5jg 5ho 5e4 5cc 9m5 9jh 9f1 8zx lxr ay6 hgu avi asu 16og 3v ige 57w 570 558 959 9d9 i4u hv2 hn2 16uo ltb lnz ln3 2df5 ldb 23 9bh 94d 2iz 4mk hxq hu6 8ul hke him le7 16ts lin 2de9 lhr aq6 b ax 94 6g a1 95 fe a2 8a bv az 97 6j 4r 2z 17 2w',
  24: 'dg bo 152 1zb 3m0 6h5 64p aq2 aiy giz g4r g17 fcb crv pho 26h ck as it xy 1rb 37s 30o 5c9 561 4w9 82y 8iy 7vu 7ca 6wa 11k 15y jp 10m 1tz 1on 360 2yw 5gp 549 4sp 4i1 8ei 7sa 7ai dd7 g7 207 yu 1uv 1qf 3bc 33c 2vc 5ft 51l 4p5 4eh 816 7oq 78q 6p6 ef 3mw 1s7 1pj 3c8 354 2x4 2rs 56x 4y1 4nd 8p6 7ze 7ka 71m dcb cn 6i1 1mv 36w 348 2y0 2tk 5ah 4zt 4qx 4g9 8fe 7u2 7fu 6y2 6h6 av 65l 31k 2zs 2w8 2so 5bd 53d 4tl 4kp 8kq 85m 7m2 76y 6q2 cuj 93 aqy 2ug 2qw 2p4 57t 50p 4uh 4mh 8q2 87e 7qi 7d6 6zu d4b 9ez fc aju 58p 555 52h 4yx 4rt 4ll 4dl 46h 7wq 7hm 72i 6mi cp7 9bf eg 8a2 4x5 4vd 4q1 4o9 4h5 4ax 88a 7xm 7je 756 6sq cvf 9d7 963 a0 gi3 4jt 4ix 4fd 4bt 8i2 86i 7re 7ii 762 6ui d3f 9gr 97v 91n 94 g3v 8ju 489 45l 421 7uy 7my 7e2 73e 6tm 6i2 cob 99n 93f 8y3 5k g0b 7yi 7t6 7pm 7l6 7gq 77u 70q 6ne 6ga cnf 9aj 957 8zv 8vf 3s fbf 7ey 7be 79m 74a 6yy 6qy 6kq cq3 9e3 98r 94b 90r 8x7 8tn 20 pik 6x6 6ve 6ru 6lm 6iy 6ei 9fv 9cb 96z 92j 8yz 8wb 8uj 8sr 8 12g hz h3 fb dj br 9z 87 6f 5j 3r 6g 4o 2w 14 2s',
  32: 'x 4k 3o 4l 5g 4m 3p 3q 6c 2t 5h 6 6d 1y 2u 12',
  33: 'dg ck bo as 9w 90 84 78 6c 5g 4k 3o 2s 1w 10 4'
};

// ISO/IEC 11172-3 synthesis window D[i] × 65536 for i = 0..256 (same source; D[512-i] = -D[i], or +D[i] at multiples
// of 64). The analysis window is C[i] = D[i] / 32.
const WIN = [
  0, -1, -1, -1, -1, -1, -1, -2, -2, -2, -2, -3, -3, -4, -4, -5, -5, -6, -7, -7, -8, -9, -10, -11, -13, -14, -16, -17, -19, -21, -24, -26, -29, -31, -35, -38, -41, -45, -49, -53, -58, -63, -68, -73,
  -79, -85, -91, -97, -104, -111, -117, -125, -132, -139, -147, -154, -161, -169, -176, -183, -190, -196, -202, -208, 213, 218, 222, 225, 227, 228, 228, 227, 224, 221, 215, 208, 200, 189, 177, 163,
  146, 127, 106, 83, 57, 29, -2, -36, -72, -111, -153, -197, -244, -294, -347, -401, -459, -519, -581, -645, -711, -779, -848, -919, -991, -1064, -1137, -1210, -1283, -1356, -1428, -1498, -1567,
  -1634, -1698, -1759, -1817, -1870, -1919, -1962, -2001, -2032, -2057, -2075, -2085, -2087, -2080, -2063, 2037, 2000, 1952, 1893, 1822, 1739, 1644, 1535, 1414, 1280, 1131, 970, 794, 605, 402, 185,
  -45, -288, -545, -814, -1095, -1388, -1692, -2006, -2330, -2663, -3004, -3351, -3705, -4063, -4425, -4788, -5153, -5517, -5879, -6237, -6589, -6935, -7271, -7597, -7910, -8209, -8491, -8755, -8998,
  -9219, -9416, -9585, -9727, -9838, -9916, -9959, -9966, -9935, -9863, -9750, -9592, -9389, -9139, -8840, -8492, -8092, -7640, -7134, 6574, 5959, 5288, 4561, 3776, 2935, 2037, 1082, 70, -998, -2122,
  -3300, -4533, -5818, -7154, -8540, -9975, -11455, -12980, -14548, -16155, -17799, -19478, -21189, -22929, -24694, -26482, -28289, -30112, -31947, -33791, -35640, -37489, -39336, -41176, -43006,
  -44821, -46617, -48390, -50137, -51853, -53534, -55178, -56778, -58333, -59838, -61289, -62684, -64019, -65290, -66494, -67629, -68692, -69679, -70590, -71420, -72169, -72835, -73415, -73908,
  -74313, -74630, -74856, -74992, 75038
];

// Scalefactor band edges for long blocks (ISO/IEC 11172-3 Table B.8); regions of the big-values area start at these.
const SFB: Record<number, number[]> = {
  44100: [0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 52, 62, 74, 90, 110, 134, 162, 196, 238, 288, 342, 418, 576],
  48000: [0, 4, 8, 12, 16, 20, 24, 30, 36, 42, 50, 60, 72, 88, 106, 128, 156, 190, 230, 276, 330, 384, 576]
};
const BITRATE: Record<number, number> = { 128: 9, 192: 11, 256: 13, 320: 14 }; // header bitrate_index
const CUTOFF: Record<number, number> = { 128: 16500, 192: 19000, 256: 20000, 320: 20000 }; // Hz; bins above are dropped (inaudible, saves bits)
const DELAY = 1057; // samples a decoder lags the input (filterbank pair 481 + MDCT overlap 576, measured); flushed by extra frames
const SCALE = 1 / 9; // the unnormalized MDCT/IMDCT pair with the sine window gains 36/4 = 9 (measured too)

// a Huffman table: each entry's code length and code, entries per row, extra bits past 15 (tables 16-31)
type Huff = { len: Uint8Array; code: Uint32Array; xlen: number; linbits: number };
let T: { ht: Huff[]; C: Float64Array; M: Float64Array; F: Float64Array; Q: Float64Array; cs: number[]; ca: number[] } | undefined;
function tables() {
  if (T) return T;
  const ht: Huff[] = [],
    lin: Record<number, number[]> = { 16: [1, 2, 3, 4, 6, 8, 10, 13], 24: [4, 5, 6, 7, 8, 9, 11, 13] };
  for (const k of Object.keys(HUFF).map(Number)) {
    const v = HUFF[k].split(' ').map((s) => parseInt(s, 36));
    ht[k] = { len: Uint8Array.from(v, (x) => x & 31), code: Uint32Array.from(v, (x) => x >>> 5), xlen: Math.sqrt(v.length), linbits: 0 };
    if (lin[k])
      lin[k].forEach((l, i) => {
        ht[k + i] = { ...ht[k], linbits: l };
      });
  }
  const C = new Float64Array(512);
  for (let i = 0; i <= 256; i++) {
    C[i] = WIN[i] / 65536 / 32;
    if (i) C[512 - i] = i % 64 ? -C[i] : C[i];
  }
  const M = new Float64Array(32 * 64),
    F = new Float64Array(18 * 36),
    Q = new Float64Array(256);
  for (let i = 0; i < 32; i++) for (let k = 0; k < 64; k++) M[i * 64 + k] = Math.cos(((2 * i + 1) * (k - 16) * Math.PI) / 64);
  // MDCT with the long-block sine window folded in: X[k] = Σ w[n] z[n] cos(π/72 (2n+19)(2k+1))
  for (let k = 0; k < 18; k++) for (let n = 0; n < 36; n++) F[k * 36 + n] = Math.sin((Math.PI / 36) * (n + 0.5)) * Math.cos((Math.PI / 72) * (2 * n + 19) * (2 * k + 1));
  for (let g = 0; g < 256; g++) Q[g] = Math.pow(2, (-(g - 210) * 3) / 16); // |x|^(3/4) × this = quantized value
  // alias-reduction butterflies from the standard's ci coefficients
  const ci = [-0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037];
  const cs = ci.map((c) => 1 / Math.sqrt(1 + c * c)),
    ca = ci.map((c) => c / Math.sqrt(1 + c * c));
  return (T = { ht, C, M, F, Q, cs, ca });
}

// Writes MSB-first bits into a zeroed byte array.
function bitWriter(buf: Uint8Array, pos = 0) {
  return {
    get pos() {
      return pos;
    },
    put(v: number, n: number) {
      while (n > 0) {
        const free = 8 - (pos & 7),
          k = n < free ? n : free;
        n -= k;
        buf[pos >> 3] |= ((v >>> n) & ((1 << k) - 1)) << (free - k);
        pos += k;
      }
    }
  };
}

function encodeMp3(channels: Float32Array[], sampleRate: number, kbps = 192, onProgress?: (p: number) => void) {
  const sfb = SFB[sampleRate],
    bri = BITRATE[kbps],
    nch = channels.length;
  if (!sfb || !bri || (nch !== 1 && nch !== 2) || channels.some((c) => c.length !== channels[0].length)) {
    throw new Error('mp3: 1 or 2 channels of one length, 44100 or 48000 Hz, 128/192/256/320 kbps');
  }
  // trust boundary: NaN/Infinity become 0 and a peak over full scale scales everything down (a copy only then): louder
  // input needs more than global_gain's coarsest step, and its frames overflowed into the next frame's data
  let peak = 0,
    bad = false;
  for (const x of channels)
    for (let i = 0; i < x.length; i++) {
      const v = Math.abs(x[i]);
      if (v > peak) peak = v;
      else if (!(v <= peak)) bad = true;
    }
  if (bad || peak > 1) {
    channels = channels.map((x) => Float32Array.from(x, (v) => (Number.isFinite(v) ? v : 0)));
    peak = 0;
    for (const x of channels) for (let i = 0; i < x.length; i++) peak = Math.max(peak, Math.abs(x[i]));
    if (peak > 1) for (const x of channels) for (let i = 0; i < x.length; i++) x[i] /= peak;
  }
  const { ht, C, M, F, Q, cs, ca } = tables();
  const n = channels[0].length,
    side = nch === 2 ? 32 : 17,
    cut = Math.min(576, Math.round((CUTOFF[kbps] / (sampleRate / 2)) * 576));
  const frames = 1 + Math.ceil((n + DELAY) / 1152); // the Info frame, then audio frames until the last sample is out
  const size = new Int32Array(frames),
    off = new Int32Array(frames + 1);
  for (let f = 0; f < frames; f++) {
    size[f] = Math.floor((144000 * kbps * (f + 1)) / sampleRate) - Math.floor((144000 * kbps * f) / sampleRate); // padding spread evenly
    off[f + 1] = off[f] + size[f];
  }
  const out = new Uint8Array(off[frames]),
    base = Math.floor((144000 * kbps) / sampleRate);
  const header = (f: number, ms: boolean) => {
    out.set([0xff, 0xfb, (bri << 4) | ((sampleRate === 48000 ? 1 : 0) << 2) | ((size[f] - base) << 1), nch === 2 ? 0x44 | (ms ? 0x20 : 0) : 0xc4], off[f]);
  };

  // Info frame (Xing layout): silent side info, then "Info", flags (frames | bytes), frame count, byte count
  header(0, false);
  const info = off[0] + 4 + side;
  out.set([0x49, 0x6e, 0x66, 0x6f, 0, 0, 0, 3], info);
  new DataView(out.buffer).setUint32(info + 8, frames - 1);
  new DataView(out.buffer).setUint32(info + 12, out.length);

  const win = new Float64Array(512),
    Y = new Float64Array(64);
  const prev: Float64Array[] = [],
    cur: Float64Array[] = [],
    xr: Float64Array[][] = [[], []],
    a: Float64Array[] = [],
    ix: Int32Array[] = [];
  for (let c = 0; c < nch; c++) {
    prev.push(new Float64Array(576));
    cur.push(new Float64Array(576));
    xr[0].push(new Float64Array(576));
    xr[1].push(new Float64Array(576));
    a.push(new Float64Array(576));
    ix.push(new Int32Array(576));
  }
  const md = new Uint8Array(4096 * 4);
  const groups = [[1], [2, 3], [5, 6], [7, 8, 9], [10, 11, 12], [13, 15]];
  // a granule's side info (layout fills it): its bits, big values, global gain, tables, regions, count1 table, ends
  type Granule = { bits: number; bv: number; g: number; t: number[]; r0: number; r1: number; c1: number; end: number; e: number[] };
  const granule = (): Granule => ({ bits: 0, bv: 0, g: 0, t: [0, 0, 0], r0: 0, r1: 0, c1: 0, end: 0, e: [] });

  // 18 polyphase blocks (32 subbands each) for granule g of channel c, then the MDCT of each subband over this granule and the last.
  function analyse(c: number, g: number, spec: Float64Array) {
    const x = channels[c],
      sub = cur[c];
    for (let tt = 0; tt < 18; tt++) {
      const s0 = (g * 18 + tt) * 32 - 480; // the window covers x[s0 .. s0+511], newest sample last
      let src: Float32Array | Float64Array = x,
        o = s0;
      if (s0 < 0 || s0 + 512 > n) {
        for (let j = 0; j < 512; j++) win[j] = s0 + j >= 0 && s0 + j < n ? x[s0 + j] : 0;
        src = win;
        o = 0;
      }
      for (let k = 0; k < 64; k++) {
        let s = 0;
        for (let j = k; j < 512; j += 64) s += C[j] * src[o + 511 - j];
        Y[k] = s;
      }
      for (let i = 0; i < 32; i++) {
        let s = 0;
        for (let k = 0; k < 64; k++) s += M[i * 64 + k] * Y[k];
        sub[tt * 32 + i] = tt & i & 1 ? -s : s; // undoes the decoder's frequency inversion of odd subbands
      }
    }
    const old = prev[c];
    for (let sb = 0; sb < 32; sb++) {
      for (let k = 0; k < 18; k++) {
        let s = 0;
        for (let m = 0; m < 18; m++) s += F[k * 36 + m] * old[m * 32 + sb] + F[k * 36 + 18 + m] * sub[m * 32 + sb];
        spec[sb * 18 + k] = s * SCALE;
      }
    }
    for (let sb = 1; sb < 32; sb++) {
      for (let i = 0; i < 8; i++) {
        // inverse of the decoder's alias butterflies
        const u = spec[sb * 18 - 1 - i],
          d = spec[sb * 18 + i];
        spec[sb * 18 - 1 - i] = u * cs[i] + d * ca[i];
        spec[sb * 18 + i] = d * cs[i] - u * ca[i];
      }
    }
    spec.fill(0, cut);
    prev[c] = sub;
    cur[c] = old;
  }

  // Bits of Huffman table t over pairs [s, e).
  function cost(q: Int32Array, s: number, e: number, t: number) {
    const { len, xlen, linbits } = ht[t];
    let b = 0;
    for (let i = s; i < e; i += 2) {
      let x = q[i],
        y = q[i + 1];
      if (x) b++;
      if (y) b++;
      if (linbits) {
        if (x > 14) {
          b += linbits;
          x = 15;
        }
        if (y > 14) {
          b += linbits;
          y = 15;
        }
      }
      b += len[x * xlen + y];
    }
    return b;
  }
  let picked = 0;
  // Cheapest table for pairs [s, e) (its bits in `picked`).
  function pick(q: Int32Array, s: number, e: number) {
    let max = 0;
    for (let i = s; i < e; i++) if (q[i] > max) max = q[i];
    picked = 0;
    if (!max) return 0;
    let cand: number[] | undefined;
    if (max < 16) cand = groups.find((g) => ht[g[0]].xlen > max);
    else
      cand = [16, 24].map((t0) => {
        let t = t0;
        while (14 + (1 << ht[t].linbits) < max) t++;
        return t;
      });
    let best = 0;
    picked = Infinity;
    for (const t of cand ?? []) {
      const b = cost(q, s, e, t);
      if (b < picked) {
        picked = b;
        best = t;
      }
    }
    return best;
  }
  // Side info for quantized values q (zero tail, count1 quads, 3 big-value regions at sfb edges); returns the bits.
  function layout(q: Int32Array, gi: Granule) {
    let i = 576;
    while (i > 1 && !q[i - 1] && !q[i - 2]) i -= 2;
    gi.end = i;
    let A = 0,
      B = 0;
    while (i > 3 && (q[i - 1] | q[i - 2] | q[i - 3] | q[i - 4]) <= 1) {
      const s = q[i - 4] + q[i - 3] + q[i - 2] + q[i - 1];
      A += ht[32].len[q[i - 4] * 8 + q[i - 3] * 4 + q[i - 2] * 2 + q[i - 1]] + s;
      B += 4 + s;
      i -= 4;
    }
    gi.bv = i >> 1;
    gi.c1 = B < A ? 1 : 0;
    let r0 = 0,
      r1 = 0; // regions: about the first third and second third of the big values
    while (r0 < 15 && sfb[r0 + 2] <= i / 3) r0++;
    while (r1 < 7 && r0 + r1 + 3 <= 22 && sfb[r0 + r1 + 3] <= (2 * i) / 3) r1++;
    gi.r0 = r0;
    gi.r1 = r1;
    gi.e = [0, Math.min(sfb[r0 + 1], i), Math.min(sfb[r0 + r1 + 2], i), i];
    let bits = Math.min(A, B);
    gi.t = [0, 0, 0];
    for (let r = 0; r < 3; r++) {
      gi.t[r] = pick(q, gi.e[r], gi.e[r + 1]);
      bits += picked;
    }
    return (gi.bits = bits);
  }
  function huffman(w: ReturnType<typeof bitWriter>, q: Int32Array, spec: Float64Array, gi: Granule) {
    for (let r = 0; r < 3; r++) {
      const t = gi.t[r];
      if (!t) continue;
      const { len, code, xlen, linbits } = ht[t];
      for (let i = gi.e[r]; i < gi.e[r + 1]; i += 2) {
        let x = q[i],
          y = q[i + 1];
        const lx = linbits && x > 14 ? x - 15 : -1,
          ly = linbits && y > 14 ? y - 15 : -1;
        if (lx >= 0) x = 15;
        if (ly >= 0) y = 15;
        w.put(code[x * xlen + y], len[x * xlen + y]);
        if (x) {
          if (lx >= 0) w.put(lx, linbits);
          w.put(spec[i] < 0 ? 1 : 0, 1);
        }
        if (y) {
          if (ly >= 0) w.put(ly, linbits);
          w.put(spec[i + 1] < 0 ? 1 : 0, 1);
        }
      }
    }
    const h = ht[gi.c1 ? 33 : 32];
    for (let i = gi.bv * 2; i < gi.end; i += 4) {
      const v = q[i] * 8 + q[i + 1] * 4 + q[i + 2] * 2 + q[i + 3];
      w.put(h.code[v], h.len[v]);
      for (let j = i; j < i + 4; j++) if (q[j]) w.put(spec[j] < 0 ? 1 : 0, 1);
    }
  }

  let streamPos = 0,
    streamEnd = 0,
    cf = 1,
    cStart = 0; // main data is one byte stream over the audio frames' data areas
  const cap = (f: number) => size[f] - 4 - side;
  for (let f = 1; f < frames; f++) {
    let mdb = streamEnd - streamPos; // main_data_begin: bytes of this frame's data that sit in earlier frames (reservoir)
    if (mdb > 511) {
      streamPos = streamEnd - 511;
      mdb = 511;
    }
    const avail = (streamEnd + cap(f) - streamPos) * 8;
    for (let gr = 0; gr < 2; gr++) for (let c = 0; c < nch; c++) analyse(c, (f - 1) * 2 + gr, xr[gr][c]);

    let ms = false; // M/S when it makes the bands' energy product smaller (fewer bits at the same noise)
    if (nch === 2) {
      let d = 0;
      for (let gr = 0; gr < 2; gr++) {
        const [l, r] = xr[gr];
        for (let b = 0; b < 22; b++) {
          let el = 1e-9,
            er = 1e-9,
            em = 1e-9,
            es = 1e-9;
          for (let i = sfb[b]; i < sfb[b + 1]; i++) {
            el += l[i] * l[i];
            er += r[i] * r[i];
            em += (l[i] + r[i]) ** 2 / 2;
            es += (l[i] - r[i]) ** 2 / 2;
          }
          d += Math.log(em * es) - Math.log(el * er);
        }
      }
      if ((ms = d < 0))
        for (const [l, r] of xr)
          for (let i = 0; i < 576; i++) {
            const m = (l[i] + r[i]) * Math.SQRT1_2;
            r[i] = (l[i] - r[i]) * Math.SQRT1_2;
            l[i] = m;
          }
    }

    md.fill(0);
    const w = bitWriter(md),
      gis: Granule[][] = [];
    for (let gr = 0; gr < 2; gr++) {
      let amax = 0;
      for (let c = 0; c < nch; c++)
        for (let i = 0; i < 576; i++) {
          const v = (a[c][i] = Math.abs(xr[gr][c][i]) ** 0.75);
          if (v > amax) amax = v;
        }
      const gi: Granule[] = [granule(), granule()];
      const bitsAt = (g: number) => {
        // both channels share one step (equal noise); Infinity past a channel's 12-bit length
        let total = 0;
        for (let c = 0; c < nch; c++) {
          const q = ix[c],
            ac = a[c],
            s = Q[g];
          for (let i = 0; i < 576; i++) {
            const v = (ac[i] * s + 0.4054) | 0;
            q[i] = v > 8206 ? 8206 : v;
          } // nint(x - 0.0946), the standard's informative quantizer
          const b = layout(q, gi[c]);
          if (b > 4095) return Infinity;
          total += b;
        }
        return total;
      };
      const budget = gr ? avail - w.pos : avail >> 1;
      // smallest step that fits the budget; lo keeps every value codable (≤ 15 + 2^13 - 1)
      let lo = Math.max(0, Math.min(255, Math.ceil(210 - (16 / 3) * Math.log2(8205 / (amax || 1))))),
        hi = 255;
      while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (bitsAt(mid) <= budget) hi = mid;
        else lo = mid + 1;
      }
      bitsAt(lo);
      for (let c = 0; c < nch; c++) {
        gi[c].g = lo;
        huffman(w, ix[c], xr[gr][c], gi[c]);
      }
      gis.push(gi);
    }

    // header and side info
    header(f, ms);
    const s = bitWriter(out, (off[f] + 4) * 8);
    s.put(mdb, 9);
    s.put(0, nch === 2 ? 3 : 5);
    s.put(0, 4 * nch); // private bits, scfsi
    for (const gi of gis)
      for (let c = 0; c < nch; c++) {
        const g = gi[c];
        s.put(g.bits, 12);
        s.put(g.bv, 9);
        s.put(g.g, 8);
        s.put(0, 4);
        s.put(0, 1); // part2_3_length, big_values, global_gain, scalefac_compress, window_switching
        s.put(g.t[0], 5);
        s.put(g.t[1], 5);
        s.put(g.t[2], 5);
        s.put(g.r0, 4);
        s.put(g.r1, 3);
        s.put(0, 1);
        s.put(0, 1);
        s.put(g.c1, 1); // preflag, scalefac_scale, count1table_select
      }
    // main data into the stream, which runs through the frames' data areas
    const bytes = (w.pos + 7) >> 3;
    for (let i = 0; i < bytes; i++, streamPos++) {
      while (streamPos >= cStart + cap(cf)) {
        cStart += cap(cf);
        cf++;
      }
      out[off[cf] + 4 + side + streamPos - cStart] = md[i];
    }
    streamEnd += cap(f);
    if (onProgress && f % 64 === 0) onProgress(f / frames);
  }
  if (onProgress) onProgress(1);
  return out;
}

if (typeof module !== 'undefined') module.exports = { encodeMp3, HUFF };
