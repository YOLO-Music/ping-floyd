//! MPEG-1 Layer III (MP3) encoder for the jam room's Export and riffs: a port of today's `renderer/mp3.ts` that writes
//! the same bytes. CBR, long blocks, L/R or M/S stereo, 44.1/48 kHz, an Info frame first so players show the duration.
//! Written from the format's public description (ISO/IEC 11172-3), as mp3.ts was: no LAME/shine (LGPL) source.
// shortcut: long blocks only (pre-echo on sharp attacks) and no psychoacoustic model (one quantizer step per granule),
// as mp3.ts; upgrade both there and here, or the byte-identical fixtures stop matching.
use std::borrow::Cow;
use std::f64::consts::{FRAC_1_SQRT_2, PI};

use crate::Error;
use crate::error::check_channels;

// Huffman code tables of ISO/IEC 11172-3 Annex B, copied from mp3.ts: per table, base-36 (code << 5 | length) for entry
// x*xlen+y (count1 tables 32 and 33: v*8+w*4+x*2+y). Tables 17-23 reuse 16 and 25-31 reuse 24, with more linbits.
const HUFF: [(usize, &str); 17] = [
    (1, "x z y 3"),
    (2, "x 1v 12 2r z 11 2t 1x 6"),
    (3, "2q 1u 12 z y 11 2t 1x 6"),
    (5, "x 1v 5i 4n 2r z 3q 3r 6e 4m 6f 14 5j 12 13 8"),
    (6, "6b 2r 4l 13 5f 1u 2s 1x 4k 3o 3p 12 2u 2t 1y 7"),
    (
        7,
        "x 1v 92 h4 eg 95 2r 2s 6e 93 4n 2w 9y 3p br fc 7c 3t av 9z g8 dl a1 21 6f 5j 88 cp 2x 16 5k 3s 4p 2y 22 a",
    ),
    (
        8,
        "2q 3n 5i g8 aw 4p 4j y 1w eg 88 2w 6e 2s 4m co 6g 2x h4 fc dk bt 95 3u bs 4n 7c a1 4q 16 ax 3s 3t 15 17 b",
    ),
    (
        9,
        "6b 4j 85 cm dk 6h 5f 3n 4k 4l 5i 6g 6c 5g 79 7a 7b 4o di 5h 86 93 4n 14 9z 6e 87 5j 3s 15 co 3r 5k 20 5l 9",
    ),
    (
        10,
        "x 1v 92 ko vd qx ax fe 2r 2s 7a av g8 ix aw 6g 9y 86 dj iw sp zu h5 5l cn br js uh 156 kq g9 6i i0 h4 tl 162 oa ju 8a 2y rt jt 10q ne iz i3 4q 2z co bs 95 a2 ei 5m 4r 17 89 7c 6h 7e 3u 3v 23 b",
    ),
    (
        11,
        "2q 3n 91 lj ug tl iw dl 4j 2r 3o 92 so fc 9z 94 9x 6d bq g7 qw rt i0 4o mf 9y h3 1gp o8 ga aw 4p vc tk rs 1ft qx ei 6h 4q p4 nc sp h6 fe dn 7e cr co av 87 bs cp 8a 3u 16 a0 3r 5k 5l 5m 2y 22 a",
    ),
    (
        12,
        "84 5f ed tj 10o yx y1 nd 6b 4j 5g 85 kn ef nc a0 f9 6c 9x cm iv qw 93 6g fa 91 di au g7 p4 co 4o sn bq jr h3 g8 eg 88 4p zs fb rs q0 fc bt 3s 21 o8 av 9z dk 94 6h 3t 16 o9 aw 7c ax 5l 2x 15 a",
    ),
    (
        13,
        "x 4k cm iv ug 19l 155 1re 11l 1ai 1or 1aj 1nw 13g 12l h9 2r 3o au h3 rs nc 13d tl rt ll sq lm rv vg jw cs di bq kn w8 1gp 17t 1wq 1m2 q1 zu qy zv ob to 11p el jr hz x4 1ih 1e1 1yi 1t6 1l6 12i 1vv 1e3 x7 nf rw ml ct vc ef 1hl 1ex 2ei 1uy 2tn 297 1ca 1t7 1d7 10s 170 1bh kt lq 1ft o8 18p 2dm 1vu 1qi 2az 22z 1wr 1fv 1yk q3 1u5 17x 10u fi 161 149 1xm 1u2 2uj 2bv 28b 1yj 1pn 224 1rg 18s 1gt y5 we dq 1sa uh 1e2 2cr 2a3 23v 298 28c 24s 1t8 1wt 1m5 19p 13i 12o 11s 12h i0 qx 13e 1d6 1xn 1sb 25o 1xo 1ik 158 1cd x9 r2 i7 en 1be mh 10q x6 13f 1gr 1cb 20d 1n0 1vx 1f1 1ce xa ge z4 a7 ve tm ru 1ez 11n 218 1sc 1zh 164 1fx 1da j1 jy nj y8 k1 1bf mi kq y3 1qk 1ho 19o wc 1d9 nh ul ku of cv 8f 6o uj sr p7 z0 17w 1v1 r0 1al 172 zy 1an pb gf fk 8g 4w 14c iz uk 1l9 1e5 18t 17y 14e ry ha b2 dr 9c 6n 5s 34 171 ks i4 z1 wd vh 1bj j2 em kx bz 9b 5r 1d 40 28 ek do fh oe mm i6 q7 a6 fj b3 eo 7k 1f 1e j 1c",
    ),
    (
        15,
        "6b as g5 1bb 15z 1vs 32h 2o9 27d 31m 2oa 2y3 2nf 20b 30s 1kd bo 4j ed o6 153 w7 1ig 19k 11k 1qh 1ah 222 1m2 10q 1gr wb h1 f9 dh li 10n uf 1go 16w zs 1l5 18p 1xm 1je 1zf 1e3 tn py p2 me 12f yv 1k8 1d4 2ax 1vt 1gp 2ay 1sa 1ca 1uz 18r q3 1af jq 11j zr 1ns 1ew 2cp 1yh 1s9 1ex 27e 1pm 17u 1mz 157 ob 1wo x3 vb 1mw 1fs 1ag 295 1u1 1jd 16x 1yi 1ka 28b 1jf zv y4 33d sn 1hk 1e0 18o 2a1 1xl 1m1 1d5 25m 1re 19m 1t7 19n 1qk r0 2p5 1bc 17s 2bt 26h 1ux 1mx 30q 296 1t6 1e2 11m 1l7 13f iz mk 289 12g 10o 1wp 1t5 1k9 1e1 2a2 1wq 1my 162 1nv 16z 1bg wc i4 1rd ug 1nt 1hl 1ft 17t 26i 1vu 1nu 2mj 1rf 1cb y3 z0 ks do 2p6 1bd 19l 161 28a 216 1fu 1ey 16y 1sb 1ez 10r kr oc 1jh 8c 24q 11l zt x5 1qi 1l6 1ai 12i 1qj 1d7 11n mj q4 gc a4 a5 2x7 1oq qx 1d6 18q 156 1u3 1m3 17v yz ln ej jw bw ct 6l 297 13e yy y2 ui 1kb 1aj 14b rv 1ak p8 h8 cs 7g 8d 31 31o 1hn 1fv 1bf 163 12j sr jv x8 lo fg b0 dp 99 24 19 1rg x7 uj qz p7 i3 ff ng j0 ek 98 5o 7h 5p 25 d",
    ),
    (
        16,
        "x 4k cm 13c 1u1 1k9 2q2 2ay 497 3or 3ez 5zg 5kc 4to 9al fd 2r 3o au hz vc 1jd 1bd 161 222 1uy 1oq 2y3 4z0 2nf 54c 88 di bq kn y0 1nt 1ft 2ju 28a 3zf 1sa 357 2wb 2q3 564 53g eh 148 iv yw 1pl 1l5 2tm 2ga 25m 3wr 3gr 68c 58s 4x8 9kd 90t ne 1ux w8 1op 1m1 2ui 2i2 4ff 423 3u3 6j0 630 5l8 9rh 9fx 8y5 89 1mx qw 1gp 1e1 2iy 4kr 4a3 6jw 3ij 698 5qk 9vx 9l9 9cd azy ei 2qy 1c9 1ah 2h6 4jv 4ej 3yj 3aj 6cs 618 5n0 5d8 9il 91p hny 96 2fe 16x 296 26i 42z 3vv 3nv 6gc 64s a25 9t9 971 9e5 lyn lu7 7e 23u 22y 20a 3xn 3uz 3jf 6fg 65o ajx 9wt 9ot 9gt hym hm6 hhq 6i 3t7 1vu 1t6 3hn 38r 6bw 624 aj1 a19 9ql 9hp i5q 8vh hji 8p9 a3 3fv 36z 1nu 33f 63w 5rg 5nw 5f0 9pp icu i7i hse lv3 lsf aum 3u 60c 2yz 2x7 2uj 5m4 5ik 9sd ifi iby i6m hta hla hfy 5il ary 5n 4zw 5jg 5ho 5e4 5cc 9m5 9jh 9f1 8zx lxr ay6 hgu avi asu 16og 3v ige 57w 570 558 959 9d9 i4u hv2 hn2 16uo ltb lnz ln3 2df5 ldb 23 9bh 94d 2iz 4mk hxq hu6 8ul hke him le7 16ts lin 2de9 lhr aq6 b ax 94 6g a1 95 fe a2 8a bv az 97 6j 4r 2z 17 2w",
    ),
    (
        24,
        "dg bo 152 1zb 3m0 6h5 64p aq2 aiy giz g4r g17 fcb crv pho 26h ck as it xy 1rb 37s 30o 5c9 561 4w9 82y 8iy 7vu 7ca 6wa 11k 15y jp 10m 1tz 1on 360 2yw 5gp 549 4sp 4i1 8ei 7sa 7ai dd7 g7 207 yu 1uv 1qf 3bc 33c 2vc 5ft 51l 4p5 4eh 816 7oq 78q 6p6 ef 3mw 1s7 1pj 3c8 354 2x4 2rs 56x 4y1 4nd 8p6 7ze 7ka 71m dcb cn 6i1 1mv 36w 348 2y0 2tk 5ah 4zt 4qx 4g9 8fe 7u2 7fu 6y2 6h6 av 65l 31k 2zs 2w8 2so 5bd 53d 4tl 4kp 8kq 85m 7m2 76y 6q2 cuj 93 aqy 2ug 2qw 2p4 57t 50p 4uh 4mh 8q2 87e 7qi 7d6 6zu d4b 9ez fc aju 58p 555 52h 4yx 4rt 4ll 4dl 46h 7wq 7hm 72i 6mi cp7 9bf eg 8a2 4x5 4vd 4q1 4o9 4h5 4ax 88a 7xm 7je 756 6sq cvf 9d7 963 a0 gi3 4jt 4ix 4fd 4bt 8i2 86i 7re 7ii 762 6ui d3f 9gr 97v 91n 94 g3v 8ju 489 45l 421 7uy 7my 7e2 73e 6tm 6i2 cob 99n 93f 8y3 5k g0b 7yi 7t6 7pm 7l6 7gq 77u 70q 6ne 6ga cnf 9aj 957 8zv 8vf 3s fbf 7ey 7be 79m 74a 6yy 6qy 6kq cq3 9e3 98r 94b 90r 8x7 8tn 20 pik 6x6 6ve 6ru 6lm 6iy 6ei 9fv 9cb 96z 92j 8yz 8wb 8uj 8sr 8 12g hz h3 fb dj br 9z 87 6f 5j 3r 6g 4o 2w 14 2s",
    ),
    (32, "x 4k 3o 4l 5g 4m 3p 3q 6c 2t 5h 6 6d 1y 2u 12"),
    (33, "dg ck bo as 9w 90 84 78 6c 5g 4k 3o 2s 1w 10 4"),
];

const WIN: [i32; 257] = [
    0, -1, -1, -1, -1, -1, -1, -2, -2, -2, -2, -3, -3, -4, -4, -5, -5, -6, -7, -7, -8, -9, -10, -11, -13, -14, -16,
    -17, -19, -21, -24, -26, -29, -31, -35, -38, -41, -45, -49, -53, -58, -63, -68, -73, -79, -85, -91, -97, -104,
    -111, -117, -125, -132, -139, -147, -154, -161, -169, -176, -183, -190, -196, -202, -208, 213, 218, 222, 225, 227,
    228, 228, 227, 224, 221, 215, 208, 200, 189, 177, 163, 146, 127, 106, 83, 57, 29, -2, -36, -72, -111, -153, -197,
    -244, -294, -347, -401, -459, -519, -581, -645, -711, -779, -848, -919, -991, -1064, -1137, -1210, -1283, -1356,
    -1428, -1498, -1567, -1634, -1698, -1759, -1817, -1870, -1919, -1962, -2001, -2032, -2057, -2075, -2085, -2087,
    -2080, -2063, 2037, 2000, 1952, 1893, 1822, 1739, 1644, 1535, 1414, 1280, 1131, 970, 794, 605, 402, 185, -45, -288,
    -545, -814, -1095, -1388, -1692, -2006, -2330, -2663, -3004, -3351, -3705, -4063, -4425, -4788, -5153, -5517,
    -5879, -6237, -6589, -6935, -7271, -7597, -7910, -8209, -8491, -8755, -8998, -9219, -9416, -9585, -9727, -9838,
    -9916, -9959, -9966, -9935, -9863, -9750, -9592, -9389, -9139, -8840, -8492, -8092, -7640, -7134, 6574, 5959, 5288,
    4561, 3776, 2935, 2037, 1082, 70, -998, -2122, -3300, -4533, -5818, -7154, -8540, -9975, -11455, -12980, -14548,
    -16155, -17799, -19478, -21189, -22929, -24694, -26482, -28289, -30112, -31947, -33791, -35640, -37489, -39336,
    -41176, -43006, -44821, -46617, -48390, -50137, -51853, -53534, -55178, -56778, -58333, -59838, -61289, -62684,
    -64019, -65290, -66494, -67629, -68692, -69679, -70590, -71420, -72169, -72835, -73415, -73908, -74313, -74630,
    -74856, -74992, 75038,
];

// Scalefactor band edges for long blocks (Table B.8); big-value regions start at these.
const SFB_44: [usize; 23] = [
    0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 52, 62, 74, 90, 110, 134, 162, 196, 238, 288, 342, 418, 576,
];
const SFB_48: [usize; 23] = [
    0, 4, 8, 12, 16, 20, 24, 30, 36, 42, 50, 60, 72, 88, 106, 128, 156, 190, 230, 276, 330, 384, 576,
];
/// Samples a decoder lags the input (filterbank 481 + MDCT overlap 576), flushed by extra frames.
pub const DECODER_DELAY: usize = 1057;
const SCALE: f64 = 1.0 / 9.0; // the unnormalized MDCT/IMDCT pair with the sine window gains 36/4
const GROUPS: [&[usize]; 6] = [&[1], &[2, 3], &[5, 6], &[7, 8, 9], &[10, 11, 12], &[13, 15]];

struct Huff {
    len: Vec<u8>,
    code: Vec<u32>,
    xlen: usize,
    linbits: u32,
}

struct Tables {
    ht: Vec<Option<Huff>>,
    c: [f64; 512],
    m: Vec<f64>,
    f: Vec<f64>,
    q: [f64; 256],
    cs: [f64; 8],
    ca: [f64; 8],
}

impl Tables {
    fn new() -> Self {
        let mut ht: Vec<Option<Huff>> = (0..34).map(|_| None).collect();
        for (k, s) in HUFF {
            let v: Vec<u32> = s.split(' ').map(|x| u32::from_str_radix(x, 36).unwrap_or(0)).collect();
            let h = |linbits| Huff {
                len: v.iter().map(|x| (x & 31) as u8).collect(),
                code: v.iter().map(|x| x >> 5).collect(),
                xlen: v.len().isqrt(),
                linbits,
            };
            match k {
                16 => (0..8).for_each(|i| ht[16 + i] = Some(h([1, 2, 3, 4, 6, 8, 10, 13][i]))),
                24 => (0..8).for_each(|i| ht[24 + i] = Some(h([4, 5, 6, 7, 8, 9, 11, 13][i]))),
                _ => ht[k] = Some(h(0)),
            }
        }
        let mut c = [0.0; 512];
        for i in 0..=256 {
            c[i] = f64::from(WIN[i]) / 65536.0 / 32.0;
            if i > 0 {
                c[512 - i] = if i % 64 == 0 { c[i] } else { -c[i] };
            }
        }
        let mut m = vec![0.0; 32 * 64];
        for i in 0..32 {
            for k in 0..64 {
                m[i * 64 + k] = ((((2 * i + 1) as i64 * (k as i64 - 16)) as f64 * PI) / 64.0).cos();
            }
        }
        // MDCT with the long-block sine window folded in: X[k] = Σ w[n] z[n] cos(π/72 (2n+19)(2k+1))
        let mut f = vec![0.0; 18 * 36];
        for k in 0..18 {
            for n in 0..36 {
                f[k * 36 + n] = ((PI / 36.0) * (n as f64 + 0.5)).sin()
                    * ((PI / 72.0) * (2 * n + 19) as f64 * (2 * k + 1) as f64).cos();
            }
        }
        let q = std::array::from_fn(|g| 2f64.powf(f64::from(-(g as i32 - 210) * 3) / 16.0));
        // alias-reduction butterflies from the standard's ci coefficients
        let ci = [-0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037];
        let cs = ci.map(|c: f64| 1.0 / (1.0 + c * c).sqrt());
        let ca = ci.map(|c: f64| c / (1.0 + c * c).sqrt());
        Self { ht, c, m, f, q, cs, ca }
    }
    fn ht(&self, t: usize) -> &Huff {
        // only the tables HUFF fills are ever asked for
        self.ht[t]
            .as_ref()
            .unwrap_or_else(|| unreachable!("no Huffman table {t}"))
    }
}

/// Writes MSB-first bits into a zeroed byte array; bits past its end are dropped, as a typed array drops them.
struct Bits {
    pos: usize,
}
impl Bits {
    fn put(&mut self, buf: &mut [u8], v: u32, mut n: u32) {
        while n > 0 {
            let free = 8 - (self.pos & 7) as u32;
            let k = n.min(free);
            n -= k;
            if let Some(b) = buf.get_mut(self.pos >> 3) {
                *b |= (((v >> n) & ((1 << k) - 1)) << (free - k)) as u8;
            }
            self.pos += k as usize;
        }
    }
}

/// A granule's side info: its bits, big values, global gain, tables, regions, count1 table, ends.
#[derive(Default, Clone, Copy)]
struct Granule {
    bits: u32,
    bv: usize,
    g: u32,
    t: [usize; 3],
    r0: usize,
    r1: usize,
    c1: usize,
    end: usize,
    e: [usize; 4],
}

/// A whole `.mp3` (the Info frame, then the audio) of 1 or 2 channels of one length at 44100 or 48000 Hz, CBR at 128,
/// 192, 256 or 320 kbps. Samples are full scale ±1: NaN/infinities count as 0, and a peak over 1 is normalized to 1.
/// `on_progress` gets 0..=1 every 64 frames and at the end.
pub fn encode_mp3<C: AsRef<[f32]>>(
    channels: &[C],
    sample_rate: u32,
    kbps: u32,
    on_progress: &mut dyn FnMut(f64),
) -> Result<Vec<u8>, Error> {
    let sfb = match sample_rate {
        44100 => &SFB_44,
        48000 => &SFB_48,
        _ => return Err(Error::Unsupported("MP3 rate or bitrate")),
    };
    let (bri, cutoff) = match kbps {
        128 => (9, 16500.0),
        192 => (11, 19000.0),
        256 => (13, 20000.0),
        320 => (14, 20000.0),
        _ => return Err(Error::Unsupported("MP3 rate or bitrate")),
    };
    check_channels(channels)?;
    let nch = channels.len();
    let x = finite_and_full_scale(channels);
    let n = x[0].len();
    let frames = 1 + (n + DECODER_DELAY).div_ceil(1152); // the Info frame, then audio frames until the last sample is out
    let bytes = |f: usize| (144_000 * u64::from(kbps) * f as u64 / u64::from(sample_rate)) as usize;
    let size: Vec<usize> = (0..frames).map(|f| bytes(f + 1) - bytes(f)).collect(); // padding spread evenly
    let mut off = vec![0; frames + 1];
    for f in 0..frames {
        off[f + 1] = off[f] + size[f];
    }
    let mut e = Mp3 {
        t: Tables::new(),
        sfb,
        nch,
        side: if nch == 2 { 32 } else { 17 },
        cut: 576.min(((cutoff / (f64::from(sample_rate) / 2.0)) * 576.0).round() as usize),
        out: vec![0; off[frames]],
        head: [
            0xff,
            0xfb,
            (bri << 4) | (u8::from(sample_rate == 48000) << 2),
            if nch == 2 { 0x44 } else { 0xc4 },
        ],
        base: bytes(1),
        size,
        off,
        stream_pos: 0,
        stream_end: 0,
        cf: 1,
        c_start: 0,
        an: (0..nch)
            .map(|_| Analysis {
                prev: [0.0; 576],
                cur: [0.0; 576],
            })
            .collect(),
        xr: [vec![[0.0; 576]; nch], vec![[0.0; 576]; nch]],
        a: vec![[0.0; 576]; nch],
        ix: vec![[0; 576]; nch],
        md: vec![0; 4096 * 4],
    };
    // the Info frame (Xing layout): silent side info, then "Info", flags (frames | bytes), frame count, byte count
    e.header(0, false);
    let info = e.side + 4;
    let total = e.out.len() as u32;
    e.out[info..info + 8].copy_from_slice(b"Info\0\0\0\x03");
    e.out[info + 8..info + 12].copy_from_slice(&(frames as u32 - 1).to_be_bytes());
    e.out[info + 12..info + 16].copy_from_slice(&total.to_be_bytes());
    for f in 1..frames {
        e.frame(f, &x);
        if f % 64 == 0 {
            on_progress(f as f64 / frames as f64);
        }
    }
    on_progress(1.0);
    Ok(e.out)
}

/// NaN/infinities as 0 and a peak over full scale scaled down, in a copy only then: louder input needs more than
/// `global_gain`'s coarsest step, and its frames would overflow into the next frame's data.
fn finite_and_full_scale<C: AsRef<[f32]>>(channels: &[C]) -> Vec<Cow<'_, [f32]>> {
    let all = || channels.iter().flat_map(|c| c.as_ref().iter());
    let peak = all().fold(0f32, |p, v| p.max(v.abs()));
    if peak <= 1.0 && all().all(|v| v.is_finite()) {
        return channels.iter().map(|c| Cow::Borrowed(c.as_ref())).collect();
    }
    let mut copy: Vec<Vec<f32>> = channels
        .iter()
        .map(|c| {
            c.as_ref()
                .iter()
                .map(|&v| if v.is_finite() { v } else { 0.0 })
                .collect()
        })
        .collect();
    let peak = f64::from(copy.iter().flatten().fold(0f32, |p, v| p.max(v.abs())));
    if peak > 1.0 {
        copy.iter_mut()
            .flatten()
            .for_each(|x| *x = (f64::from(*x) / peak) as f32);
    }
    copy.into_iter().map(Cow::Owned).collect()
}

/// The polyphase filterbank and MDCT of one channel, granule by granule.
struct Analysis {
    prev: [f64; 576], // the last granule's 18 polyphase blocks of 32 subbands
    cur: [f64; 576],
}

impl Analysis {
    /// The spectrum of granule `g` of `x` into `spec`: 18 polyphase blocks, then each subband's MDCT over this
    /// granule and the last, then the inverse of the decoder's alias butterflies; bins from `cut` up dropped.
    fn granule(&mut self, t: &Tables, x: &[f32], g: usize, cut: usize, spec: &mut [f64; 576]) {
        let n = x.len() as isize;
        let mut win = [0.0; 512];
        let mut y = [0.0; 64];
        for tt in 0..18 {
            let s0 = ((g * 18 + tt) * 32) as isize - 480; // the window covers x[s0 .. s0+511], newest sample last
            for (j, w) in win.iter_mut().enumerate() {
                let i = s0 + j as isize;
                *w = if i >= 0 && i < n { f64::from(x[i as usize]) } else { 0.0 };
            }
            for (k, yk) in y.iter_mut().enumerate() {
                let mut s = 0.0;
                for j in (k..512).step_by(64) {
                    s += t.c[j] * win[511 - j];
                }
                *yk = s;
            }
            for i in 0..32 {
                let mut s = 0.0;
                for k in 0..64 {
                    s += t.m[i * 64 + k] * y[k];
                }
                self.cur[tt * 32 + i] = if tt & i & 1 == 1 { -s } else { s }; // undoes the decoder's inversion of odd subbands
            }
        }
        for sb in 0..32 {
            for k in 0..18 {
                let mut s = 0.0;
                for m in 0..18 {
                    s += t.f[k * 36 + m] * self.prev[m * 32 + sb] + t.f[k * 36 + 18 + m] * self.cur[m * 32 + sb];
                }
                spec[sb * 18 + k] = s * SCALE;
            }
        }
        for sb in 1..32 {
            for i in 0..8 {
                let (u, d) = (spec[sb * 18 - 1 - i], spec[sb * 18 + i]);
                spec[sb * 18 - 1 - i] = u * t.cs[i] + d * t.ca[i];
                spec[sb * 18 + i] = d * t.cs[i] - u * t.ca[i];
            }
        }
        spec[cut..].fill(0.0);
        std::mem::swap(&mut self.prev, &mut self.cur);
    }
}

/// Bits of Huffman table `t` over the pairs of `q`.
fn cost(t: &Huff, q: &[i32]) -> u32 {
    let mut b = 0;
    for [x, y] in q.as_chunks::<2>().0 {
        let (mut x, mut y) = (*x as usize, *y as usize);
        b += u32::from(x > 0) + u32::from(y > 0);
        if t.linbits > 0 {
            if x > 14 {
                b += t.linbits;
                x = 15;
            }
            if y > 14 {
                b += t.linbits;
                y = 15;
            }
        }
        b += u32::from(t.len[x * t.xlen + y]);
    }
    b
}

/// The cheapest table for the pairs of `q`, and its bits (table 0, 0 bits: all zero).
fn pick(t: &Tables, q: &[i32]) -> (usize, u32) {
    let max = q.iter().copied().max().unwrap_or(0) as usize;
    if max == 0 {
        return (0, 0);
    }
    let escalate = |mut t0: usize| {
        while 14 + (1 << t.ht(t0).linbits) < max {
            t0 += 1;
        }
        t0
    };
    let cand: Vec<usize> = if max < 16 {
        GROUPS
            .iter()
            .find(|g| t.ht(g[0]).xlen > max)
            .map_or(vec![], |g| g.to_vec())
    } else {
        vec![escalate(16), escalate(24)]
    };
    let mut best = (0, u32::MAX);
    for k in cand {
        let b = cost(t.ht(k), q);
        if b < best.1 {
            best = (k, b);
        }
    }
    best
}

/// Side info for quantized values `q` (zero tail, count1 quads, 3 big-value regions at sfb edges); returns the bits.
fn layout(t: &Tables, sfb: &[usize; 23], q: &[i32; 576], gi: &mut Granule) -> u32 {
    let mut i = 576;
    while i > 1 && q[i - 1] == 0 && q[i - 2] == 0 {
        i -= 2;
    }
    gi.end = i;
    let (mut a, mut b) = (0u32, 0u32);
    while i > 3 && (q[i - 1] | q[i - 2] | q[i - 3] | q[i - 4]) <= 1 {
        let s = (q[i - 4] + q[i - 3] + q[i - 2] + q[i - 1]) as u32;
        a += u32::from(t.ht(32).len[(q[i - 4] * 8 + q[i - 3] * 4 + q[i - 2] * 2 + q[i - 1]) as usize]) + s;
        b += 4 + s;
        i -= 4;
    }
    gi.bv = i >> 1;
    gi.c1 = usize::from(b < a);
    let (mut r0, mut r1) = (0, 0); // regions: about the first third and second third of the big values
    while r0 < 15 && sfb[r0 + 2] * 3 <= i {
        r0 += 1;
    }
    while r1 < 7 && r0 + r1 + 3 <= 22 && sfb[r0 + r1 + 3] * 3 <= 2 * i {
        r1 += 1;
    }
    gi.r0 = r0;
    gi.r1 = r1;
    gi.e = [0, sfb[r0 + 1].min(i), sfb[r0 + r1 + 2].min(i), i];
    let mut bits = a.min(b);
    for r in 0..3 {
        let (k, b) = pick(t, &q[gi.e[r]..gi.e[r + 1]]);
        gi.t[r] = k;
        bits += b;
    }
    gi.bits = bits;
    bits
}

fn huffman(t: &Tables, w: &mut Bits, md: &mut [u8], q: &[i32; 576], spec: &[f64; 576], gi: &Granule) {
    let sign = |v: f64| u32::from(v < 0.0);
    for r in 0..3 {
        if gi.t[r] == 0 {
            continue;
        }
        let h = t.ht(gi.t[r]);
        for i in (gi.e[r]..gi.e[r + 1]).step_by(2) {
            let (mut x, mut y) = (q[i] as usize, q[i + 1] as usize);
            let esc = |v: usize| (h.linbits > 0 && v > 14).then(|| (v - 15) as u32);
            let (lx, ly) = (esc(x), esc(y));
            if lx.is_some() {
                x = 15;
            }
            if ly.is_some() {
                y = 15;
            }
            w.put(md, h.code[x * h.xlen + y], u32::from(h.len[x * h.xlen + y]));
            if x > 0 {
                if let Some(l) = lx {
                    w.put(md, l, h.linbits);
                }
                w.put(md, sign(spec[i]), 1);
            }
            if y > 0 {
                if let Some(l) = ly {
                    w.put(md, l, h.linbits);
                }
                w.put(md, sign(spec[i + 1]), 1);
            }
        }
    }
    let h = t.ht(if gi.c1 == 1 { 33 } else { 32 });
    for i in (gi.bv * 2..gi.end).step_by(4) {
        let v = (q[i] * 8 + q[i + 1] * 4 + q[i + 2] * 2 + q[i + 3]) as usize;
        w.put(md, h.code[v], u32::from(h.len[v]));
        for j in i..i + 4 {
            if q[j] != 0 {
                w.put(md, sign(spec[j]), 1);
            }
        }
    }
}

/// Mid/side when it makes the bands' energy product smaller (fewer bits at the same noise); turns `xr` into M/S then.
fn mid_side(sfb: &[usize; 23], xr: &mut [Vec<[f64; 576]>; 2]) -> bool {
    let mut d = 0.0;
    for gr in xr.iter() {
        let (l, r) = (&gr[0], &gr[1]);
        for b in 0..22 {
            let (mut el, mut er, mut em, mut es) = (1e-9, 1e-9, 1e-9, 1e-9);
            for i in sfb[b]..sfb[b + 1] {
                el += l[i] * l[i];
                er += r[i] * r[i];
                em += (l[i] + r[i]) * (l[i] + r[i]) / 2.0;
                es += (l[i] - r[i]) * (l[i] - r[i]) / 2.0;
            }
            d += (em * es).ln() - (el * er).ln();
        }
    }
    let ms = d < 0.0;
    if ms {
        for gr in xr.iter_mut() {
            let [l, r] = &mut gr[..] else { continue };
            for i in 0..576 {
                let m = (l[i] + r[i]) * FRAC_1_SQRT_2;
                r[i] = (l[i] - r[i]) * FRAC_1_SQRT_2;
                l[i] = m;
            }
        }
    }
    ms
}

/// The encoder's state across frames. The main data is one byte stream through the audio frames' data areas.
struct Mp3 {
    t: Tables,
    sfb: &'static [usize; 23],
    nch: usize,
    side: usize,
    cut: usize,
    size: Vec<usize>,
    off: Vec<usize>,
    out: Vec<u8>,
    head: [u8; 4],
    base: usize,
    stream_pos: i64,
    stream_end: i64,
    cf: usize,
    c_start: i64,
    an: Vec<Analysis>,
    xr: [Vec<[f64; 576]>; 2], // per granule, per channel
    a: Vec<[f64; 576]>,       // |xr|^(3/4)
    ix: Vec<[i32; 576]>,      // quantized
    md: Vec<u8>,
}

impl Mp3 {
    fn header(&mut self, f: usize, ms: bool) {
        let [b0, b1, b2, b3] = self.head;
        let pad = (self.size[f] - self.base) as u8;
        let o = self.off[f];
        self.out[o..o + 4].copy_from_slice(&[b0, b1, b2 | (pad << 1), b3 | if ms { 0x20 } else { 0 }]);
    }
    /// Main data bytes a frame can hold.
    fn cap(&self, f: usize) -> i64 {
        (self.size[f] - 4 - self.side) as i64
    }

    fn frame<C: AsRef<[f32]>>(&mut self, f: usize, x: &[C]) {
        let mut mdb = self.stream_end - self.stream_pos; // main_data_begin: this frame's bytes in earlier frames (reservoir)
        if mdb > 511 {
            self.stream_pos = self.stream_end - 511;
            mdb = 511;
        }
        let avail = (self.stream_end + self.cap(f) - self.stream_pos) * 8;
        for gr in 0..2 {
            for c in 0..self.nch {
                self.an[c].granule(&self.t, x[c].as_ref(), (f - 1) * 2 + gr, self.cut, &mut self.xr[gr][c]);
            }
        }
        let ms = self.nch == 2 && mid_side(self.sfb, &mut self.xr);

        self.md.fill(0);
        let mut w = Bits { pos: 0 };
        let mut gis = [[Granule::default(); 2]; 2];
        for gr in 0..2 {
            let budget = if gr == 1 { avail - w.pos as i64 } else { avail >> 1 };
            gis[gr] = self.quantize(gr, budget);
            for c in 0..self.nch {
                huffman(&self.t, &mut w, &mut self.md, &self.ix[c], &self.xr[gr][c], &gis[gr][c]);
            }
        }

        self.header(f, ms);
        let mut s = Bits {
            pos: (self.off[f] + 4) * 8,
        };
        let out = &mut self.out;
        s.put(out, mdb as u32, 9);
        s.put(out, 0, if self.nch == 2 { 3 } else { 5 });
        s.put(out, 0, 4 * self.nch as u32); // private bits, scfsi
        for gi in &gis {
            for g in &gi[..self.nch] {
                s.put(out, g.bits, 12); // part2_3_length
                s.put(out, g.bv as u32, 9);
                s.put(out, g.g, 8);
                s.put(out, 0, 4); // scalefac_compress
                s.put(out, 0, 1); // window_switching
                for &t in &g.t {
                    s.put(out, t as u32, 5);
                }
                s.put(out, g.r0 as u32, 4);
                s.put(out, g.r1 as u32, 3);
                s.put(out, 0, 2); // preflag, scalefac_scale
                s.put(out, g.c1 as u32, 1);
            }
        }
        // the main data into the stream; bytes past the last frame are dropped
        for i in 0..w.pos.div_ceil(8) {
            while self.cf < self.size.len() && self.stream_pos >= self.c_start + self.cap(self.cf) {
                self.c_start += self.cap(self.cf);
                self.cf += 1;
            }
            if self.cf < self.size.len() {
                self.out[self.off[self.cf] + 4 + self.side + (self.stream_pos - self.c_start) as usize] = self.md[i];
            }
            self.stream_pos += 1;
        }
        self.stream_end += self.cap(f);
    }

    /// Quantizes granule `gr` with the smallest step whose bits fit `budget` (both channels share it: equal noise).
    fn quantize(&mut self, gr: usize, budget: i64) -> [Granule; 2] {
        let mut amax = 0f64;
        for c in 0..self.nch {
            for i in 0..576 {
                let v = self.xr[gr][c][i].abs().powf(0.75);
                self.a[c][i] = v;
                amax = amax.max(v);
            }
        }
        let mut gi = [Granule::default(); 2];
        // lo keeps every value codable (≤ 15 + 2^13 - 1)
        let amax = if amax == 0.0 { 1.0 } else { amax };
        let mut lo = (210.0 - (16.0 / 3.0) * (8205.0 / amax).log2()).ceil().clamp(0.0, 255.0) as usize;
        let mut hi = 255;
        while lo < hi {
            let mid = lo.midpoint(hi);
            if self.bits_at(mid, &mut gi) <= budget {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        self.bits_at(lo, &mut gi);
        for g in &mut gi {
            g.g = lo as u32;
        }
        gi
    }

    /// Quantizes at step `g` into `ix` and lays it out; `i64::MAX` past a channel's 12-bit length.
    fn bits_at(&mut self, g: usize, gi: &mut [Granule; 2]) -> i64 {
        let mut total = 0;
        let s = self.t.q[g];
        for c in 0..self.nch {
            let (q, ac) = (&mut self.ix[c], &self.a[c]);
            for i in 0..576 {
                q[i] = ((ac[i] * s + 0.4054) as i32).min(8206); // nint(x - 0.0946), the standard's informative quantizer
            }
            let b = layout(&self.t, self.sfb, q, &mut gi[c]);
            if b > 4095 {
                return i64::MAX;
            }
            total += i64::from(b);
        }
        total
    }
}
