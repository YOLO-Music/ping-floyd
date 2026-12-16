// pf-host: Ping Floyd's native guitar engine, a helper process that Electron's main.js runs (desktop only).
// It opens an audio interface (ASIO on Windows, or any device through WASAPI, exclusive or shared mode; CoreAudio on
// macOS) and runs the guitar input through a rack of
// hosted VST3 plug-ins in the driver callback: PRE effects -> the amp (TONE3000's plug-in, which the user installs;
// optional; on macOS its AU if there's no VST3) -> POST effects. It plays the result on an output pair of the
// interface when monitoring is on (hearing yourself at the driver's latency), mixes a backing track in after the rack,
// and sends both to the call: the track there is delayed by the round trip (driver in + out + plug-ins), so friends
// hear it in time with what you played to it. It is a console of up to 16 such strips (each an input or a stereo pair
// of the one interface, with its own rack and fader); until told otherwise, one.
//
// Protocol (one JSON object per line):
//   stdin   commands  {"id": 1, "cmd": "open", ...}; closing stdin quits cleanly
//   fd 3    replies   {"id": 1, "ok": true, ...} / {"id": 1, "ok": false, "error": "..."} (stderr when fd 3 isn't open;
//           stderr is left to the plug-ins' own logging, so it can't land inside a reply)
//           events    {"event": "ready" | "stats" | "levels" | "editor" | "closed" | "error" | "track" | "aux" (lost: the aux device stopped, closed), ...}
//   stdout  PCM only: two stereo call buses, float32 48 kHz interleaved as b0L b0R b1L b1R (always 4 channels), unclamped,
//           10 ms chunks. Bus 0 (the instrument bus) = its send strips + the delayed track; bus 1 (the voice bus) = its send
//           strips only. Each pair is renderer/app-audio.js's format once split.
// Commands: list; open {type, device, output?, rate, buffer} (every channel; type "Windows Audio..." (WASAPI): device is the
//   input and output the output device, opened at exactly 48 kHz); route {inputs: [i] | [i, i+1], outputs: [o, o+1]};
//   close; load {path?: only with --test (pf-host.test.js)} (the amp); amp {on}; add {side: "pre" | "post", index, file, uid}; remove {slot}; move {slot, side,
//   index}; bypass {slot, on}; rack; editor {slot?, show}; getState {slot?}; setState {slot?, state}; monitor {on, guitar?};
//   track {load?: path, play?, seek?: s, loop?, volume?: 0-1, unload?}; stats (also pcmDropped: blocks of call PCM dropped
//   since launch, stdout not read in time; trackUnderruns: blocks the backing track's reader didn't have ready);
//   meters {on} (the levels events; default on). Slot 0 (or none) is the amp.
//   add's uid "builtin:reverb" | "builtin:delay" | "builtin:eq" | "builtin:compressor" is a built-in effect (pf-fx.h, no file).
// The console: strips {list: [{id, inputs: [i] | [i, j], bus?: 0 | 1}]} (1-16; a surviving id keeps its rack and mix, a new
//   one starts with send off: private until its mix sends it); mix {strip?,
//   gain?: dB up to 18, pan?: -1..1, mute?, solo?, send?, monitor?, trim?: -24..24 dB, the input gain before the rack (a take records after it)}; mix {strip: "track", send?} is the track bus's own
//   Send (only send; default on; "track" is no strip's id). The rack commands and route's inputs take strip? (an id;
//   none: the first). Until the first strips command there is one strip, "main", and monitor {on, guitar?} also sets its
//   monitor (as before strips); after it, monitor {on} is the master switch. The call = the send strips post-fader + the
//   delayed track while its send is on (bus 1: its send strips alone); the monitor = the monitor strips (the soloed ones
//   while any is) + track + click. "levels" (20x a second):
//   {strips: {<id>: {peak, rms, in: the input's peak before the trim}}, bus: {call: {peak}, voice: {peak}, monitor: {peak}}}, post-fader dBFS (a bus peak above 0
//   is over full scale: the monitor clamps it, the call buses go on unclamped), once a strips command came.
// A second input device (aux {type, device}; aux {off: true}; close closes it too), e.g. the built-in mic beside the
//   interface: input-only, at its own rate (CoreAudio: never switched; Windows audio shared: Windows converts to 48 kHz)
//   resampled into the 48 kHz engine, its channels numbered from 64 (AUX_BASE: an input >= 64 is aux channel input - 64;
//   mainInputs says how many the interface has), drift-corrected into the main clock. open, aux and deviceInfo answer inputNames (main, then
//   "<aux>: <channel>"), mainInputs, aux (its name or null) and auxLatencySamples (its input latency + the resampler's
//   FIFO); stats has aux {underruns, overruns, fill, ratio, steer (its slow part), in, out (frames read, frames made), rate}. With no callbacks for a second, or its rate moved by
//   another app, it is closed: event {aux, lost: <name>, rate?: the new rate} (main reopens it once). A take of an aux strip is placed by that path (+ main output
//   latency) instead of the main input latency. Type "null": 2 channels, 330 Hz and 440 Hz + what the null device's output
//   1 plays (a mic in the room), on its own clock 0.05% fast.
// The jam room (positions in 48 kHz samples): jam.load {tracks: [{gain?, pan?, mute?, solo?, stereo?, eq?, clips: [{file, start,
//   in?, length?, gain?: 0-4 linear, fadeIn?, fadeOut?: samples, linear ramps inside the clip, dry?: into the track's dry
//   pair instead of the track bus, heard only through the one strip whose input is 128 + the track (JAM_BASE: its rack's
//   latency read ahead for, so it lines up with the track; the track's EQ and mono sum as on the bus, not its fader, pan, mute or solo; it moves neither
//   the track delay nor roundTripMs, and its call share goes through the track delay, landing with the track (#701); its takes placed with 0 latency)}]}]}; jam.play; jam.stop; jam.seek {pos}; jam.loop
//   {start, end} (none: off); jam.mix {track, gain?, pan?, mute?, solo?, stereo?, eq?} (eq {low, mid, high: dB, freq, hp}:
//   the track's EQ, JamTrack); jam.arm {takes: [{strip?, file: .wav | .flac, dry?}] (or file for the
//   first strip), adjust?: ±48000 samples of extra compensation} (a take per strip, all from the same sample; new files only;
//   dry: true also records <name>-dry.<ext> beside it: the strip's input after the trim, before the rack; none or file null: disarm); jam.record {on}; jam.tempo {bpm?:
//   20-300, beats?: 1-12, click?, level?: 0-1, countIn?: 0-2 bars}; jam.state. Each answers the state (with tempo; recorded: the take's samples; bytes: its biggest FLAC so far, of `encoded` samples); events
//   "jam" (4x a second) and "take.done" {file, latencySamples, dropped, underruns, passes: [{in, start, length}],
//   takes: [{strip, file, latencySamples, passes, dry: {file, latencySamples, passes}}]} (the first take's fields at the top, but dry): each
//   take as clips (one, or one per loop pass), placed by the round trip and its strip's plug-ins. The metronome's click is on the monitor outputs only.
// Render (a MIDI region's bounce; no device needed, one at a time, refused while a take records): render {render: id,
//   file: a new .flac | .wav, notes: [on, length, key, velocity, …] (samples from the region's start), length, pre?: 0-2 s
//   (0.5 s), tail?: 0-10 s (10 s), sound: {kind: keys | bass | pad | drums} (PfSynth, pf-synth.h) | {plugin: {file, uid?},
//   state?: base64}, rt?}; render.stop {render}. Events render {render, pct}, render.done {render, file, end, pre, tail,
//   peak, latencySamples}, render.error {render, error} ("stopped" after render.stop or jam.record {on}), sent once
//   the render is gone (the next one may start).
// pf-host --scan [--skip <file>]...: lists the VST3 effects and instruments in the standard folders as JSON lines on stdout
//   ({"scanning": file}, then {"plugin": {..., inst, cid}} per plug-in, then {"done": true}) and quits. main.js runs it as its own
//   process with a timeout, so a plug-in that crashes or hangs while scanned never takes down the engine or the call.
// Device type "null" has no audio I/O: an internal clock, 4 inputs and 4 outputs (tests, CI). Inputs 1-2 are quiet test
// tones (110 and 220 Hz); inputs 3-4 are outputs 1-2 coming back after the reported round trip (in + out latency, one
// buffer each), like a player playing along exactly in time to what they hear. With --test, open's latency {in?, out?:
// {device?, safety?, stream?}} adds made-up CoreAudio latency terms (0-12000 samples) to each side: the loopback comes back
// after them too, and pf-host's figure must count them.
// Licence: AGPLv3 (see ../LICENSE.md): JUCE under its AGPLv3 option, the ASIO SDK under GPLv3.
#define _CRT_SECURE_NO_WARNINGS // _open for NUL below
#include <JuceHeader.h>
#include "pf-synth.h"
#include <cstdio>
#include <future>
#include <iostream>
#include <map>
#include <thread>

#if JUCE_WINDOWS
 #include <fcntl.h>
 #include <io.h>
 #define pf_dup _dup
 #define pf_dup2 _dup2
 #define pf_fdopen _fdopen
#else
 #include <fcntl.h>
 #include <unistd.h>
 #define pf_dup dup
 #define pf_dup2 dup2
 #define pf_fdopen fdopen
#endif

using namespace juce;
#include "pf-fx.h" // the built-in effects

static FILE* replies = stderr; // fd 3 once initialise opens it (repliesFile): one fprintf per line, under the FILE's lock
static void emit (const var& v) { std::fprintf (replies, "%s\n", JSON::toString (v, true).toRawUTF8()); std::fflush (replies); }

static var object (std::initializer_list<std::pair<const char*, var>> props)
{
    auto* o = new DynamicObject();
    for (auto& [k, v] : props) o->setProperty (k, v);
    return var (o);
}

// A JSON number in [lo, hi] (and whole, if asked): every command's numeric check. NaN and infinities fail.
static bool num (const var& v, double lo, double hi, bool whole = false)
{
    if (! (v.isInt() || v.isInt64() || v.isDouble())) return false;
    const double x = v;
    return x >= lo && x <= hi && (! whole || x == std::floor (x));
}
// The pan law everywhere (strips, jam tracks): a balance, centre is unity on both sides
static std::array<float, 2> balance (float g, float p) { return { g * jmin (1.0f, 1.0f - p), g * jmin (1.0f, 1.0f + p) }; }
// A gain ramped over a block: sample i of n, from the last block's value to this one's (no clicks)
static float ramp (float from, float to, int i, int n) { const float f = (float) i / (float) n; return from + (to - from) * f; }

// stdout carries data only: keep a private copy of it and point fd 1 at the null device, so a plug-in that prints
// can't corrupt it.
static FILE* privateStdout()
{
    const int fd = pf_dup (1);
#if JUCE_WINDOWS
    _setmode (fd, _O_BINARY);
    const int nul = _open ("NUL", _O_WRONLY);
#else
    const int nul = ::open ("/dev/null", O_WRONLY);
#endif
    if (nul >= 0) pf_dup2 (nul, 1);
    return pf_fdopen (fd, "wb");
}

// The replies' own pipe: fd 3 when main.js passed one (stdio[3]), else stderr (pf-host run by hand)
static FILE* repliesFile()
{
#if JUCE_WINDOWS
    // an unopened fd would call the CRT's invalid parameter handler, which ends the process
    const auto old = _set_thread_local_invalid_parameter_handler ([] (const wchar_t*, const wchar_t*, const wchar_t*, unsigned, uintptr_t) {});
    const bool open = _get_osfhandle (3) != -1;
    _set_thread_local_invalid_parameter_handler (old);
    if (! open) return stderr;
    _setmode (3, _O_BINARY);
#else
    if (fcntl (3, F_GETFD) == -1) return stderr;
#endif
    auto* f = pf_fdopen (3, "wb");
    return f != nullptr ? f : stderr;
}

// Where TONE3000's installer puts the plug-in (system-wide or per user): its VST3, else (macOS) its AU.
static File findPlugin()
{
    const auto dirs = VST3PluginFormat().getDefaultLocationsToSearch();
    for (int i = 0; i < dirs.getNumPaths(); ++i)
        if (auto f = dirs[i].getChildFile ("TONE3000.vst3"); f.exists()) return f;
#if JUCE_MAC
    for (auto* d : { "~/Library/Audio/Plug-Ins/Components", "/Library/Audio/Plug-Ins/Components" })
        if (auto f = File (String (d).replace ("~", File::getSpecialLocation (File::userHomeDirectory).getFullPathName()))
                         .getChildFile ("TONE3000.component"); f.exists())
            return f;
#endif
    return {};
}

// One direction of a device's latency by Apple's formula, in samples at toRate: the device's latency + its safety offset +
// its first stream's latency (its own samples, at its rate) + the I/O buffer (already at toRate).
static int fullLatency (int device, int safety, int stream, double rate, double toRate, int buffer)
{
    return (int) std::lround ((device + safety + stream) * toRate / rate) + buffer;
}
#if JUCE_WINDOWS
void pfNoPowerThrottling(); // pf-win.cpp
#endif
#if JUCE_MAC
bool pfMacLatency (const char* name, bool input, int terms[3], double& rate); // pf-mac.cpp
// That figure for a CoreAudio device by name (0: not found, or no streams that way). JUCE reads the four terms from the
// private aggregate device it builds of the input and output devices, which isn't known to carry each device's own (a
// MacBook mic's stream latency is ~50 ms), so pf-host takes the larger of the two (#534). A name JUCE numbered (two
// devices alike: "Mic (2)") isn't found: JUCE's figure alone.
static int macLatency (const String& name, bool input, int buffer, double toRate)
{
    int t[3];
    double rate;
    return pfMacLatency (name.toRawUTF8(), input, t, rate) ? fullLatency (t[0], t[1], t[2], rate, toRate, buffer) : 0;
}
#endif

// A hosted plug-in in the rack. Owned by App; the audio thread only sees the chain of pointers (Engine::chain).
struct Slot
{
    int id = 0;
    String uid, name;
    std::unique_ptr<AudioProcessor> plugin; // a hosted plug-in, or a built-in effect (pf-fx.h)
    std::atomic<bool> bypass { false };
};

// A fader of the console: one input (duplicated to stereo) or a stereo pair of the open interface through its own rack
// (PRE -> amp -> POST), then its fader. Owned by App; the audio thread sees the engine's list of pointers (Engine::strips).
struct Strip
{
    String id;
    // the rack (message thread)
    std::unique_ptr<Slot> amp; // slot 0
    std::vector<std::unique_ptr<Slot>> pre, post;
    bool ampOn = true;
    float db = 0; // the fader as set, for replies
    // the audio thread's view: the chain is swapped under the engine's lock, the rest are atomics
    std::vector<Slot*> chain;
    std::atomic<int> in0 { 0 }, in1 { -1 }, bus { 0 }; // bus: which call bus it's sent on (0 instrument, 1 voice)
    AudioBuffer<float> work { 2, 64 }; // after the rack (pre-fader: what a take records)
    std::atomic<float> gain { 1 }, pan { 0 }, trim { 1 }; // trim: the input gain, before the rack
    float trimDb = 0, t = 1; // the trim as set (replies); its gain in the last block (ramped)
    std::atomic<bool> mute { false }, solo { false }, send { true }, monitor { false };
    std::atomic<unsigned> seq { 0 }; // odd while a mix stores the atomics above: the audio thread then keeps last block's (#530)
    float l = 1, r = 1, s = 1, m = 0; // the fader's sides, send and monitor in the last block: each ramps to its new value over a block
    std::atomic<float> peak { 0 }, sumSq { 0 }, inPeak { 0 }; // post-fader meter and the input's peak before the trim, since the last read
    std::atomic<int> count { 0 };

    int latency() const { int n = 0; for (auto* p : chain) n += p->plugin->getLatencySamples(); return n; } // message thread (which alone writes the chain), or the callback under the engine lock
};
// A strip input from 128 up is jam track (input - 128)'s dry pair: its dry: true clips, for a mix track's rack (#513)
static constexpr int JAM_BASE = 128;

// A second input device (the built-in mic, say) beside the interface, on its own clock: its callback fills a lock-free
// FIFO, and the engine's callback reads it through a linear resampler whose ratio is nudged (at most 0.1%) to hold the
// FIFO at its target, so the two clocks' drift never runs it dry or over. Owned by App; the engine sees a pointer.
struct Aux final : AudioIODeviceCallback
{
    static constexpr int RING = 1 << 15;
    static constexpr double MAX_DEV = 0.001;
    std::unique_ptr<AudioIODevice> device; // none: the null test device, written by the engine's callback (pumpNullAux)
    String name;
    StringArray names; // its channels
    int channels = 2, block = 64, inLatency = 64; // block, inLatency, the FIFO: in its own samples
    double rate = 48000, base = 1; // its rate, and its samples per engine (48 kHz) sample
    double tone = 330; // the null aux's first channel (tests)
    // above 48 kHz: an 8th-order Butterworth low-pass at 20 kHz (4 biquads per channel), run on its thread before the FIFO,
    // so nothing above the engine's 24 kHz folds back into the hearing range when the resampler drops to 48 kHz
    std::vector<std::array<IIRFilter, 4>> lowpass;
    void setLowpass()
    {
        lowpass = std::vector<std::array<IIRFilter, 4>> (rate > 48000 ? (size_t) channels : 0); // IIRFilter: no copies
        for (auto& ch : lowpass)
            for (int k = 0; k < 4; ++k) // Butterworth: the k-th section's Q = 1 / (2 cos ((2k + 1) pi / 16))
                ch[(size_t) k].setCoefficients (IIRCoefficients::makeLowPass (rate, 20000.0, 1.0 / (2.0 * std::cos ((2 * k + 1) * MathConstants<double>::pi / 16.0))));
    }
    AbstractFifo fifo { RING };
    AudioBuffer<float> ring;
    std::atomic<int> underruns { 0 }, overruns { 0 };
    std::atomic<int64> blocks { 0 }; // its callbacks: App's timer sees them stop (unplugged)
    std::atomic<float> fillNow { 0 }, ratioNow { 1 }, steerNow { 1 }; // steerNow: the PI's slow part alone (the clocks' learned ratio)
    std::atomic<int64> framesIn { 0 }, framesOut { 0 }; // aux frames read, engine frames made of them: the long-term ratio
    std::atomic<int> nudge { 0 }; // pf-host.test.js only (auxNudge): a fill step, > 0 the engine pauses reading that many frames, < 0 drops them
    // the null test device: no thread of its own. The engine's callback writes its blocks on the engine's own frame count,
    // so a stalled or bursting test machine (macOS CI) can't step its clock against the engine's (a fill step: a jump)
    AudioBuffer<float> simIns;
    int64 simEngine = 0, simDone = 0; // the engine's frames since it opened, its own frames written

    ~Aux() override { if (device) device->stop(); }
    // the FIFO's fill it holds: two of its blocks of jitter, the engine's block, and a margin (to marginMax: 20 ms).
    // Owner: no drifts. Each margin change moves the vocal against the guitar, so
    // it settles once: it doubles at each underrun in the first 10 s after open, then is frozen (calls and takes alike)
    // but for a device really struggling (3 underruns within 10 s: doubles again). It never shrinks; a reopen resets it.
    // The ratio steer (not the margin) keeps the two clocks from drifting apart.
    std::atomic<int> margin { 64 };
    int marginMax = 960;
    int target (int n) const { return 2 * block + (int) std::ceil (n * base) + margin; }

    // ----- the aux device's thread: overrun (the engine isn't reading): drop and count
    void write (const float* const* in, int numIn, int n)
    {
        ++blocks;
        if (fifo.getFreeSpace() < n) { ++overruns; return; }
        int s1, n1, s2, n2;
        fifo.prepareToWrite (n, s1, n1, s2, n2);
        for (int c = 0; c < channels; ++c)
        {
            const float* x = c < numIn ? in[c] : nullptr;
            if (x == nullptr) { ring.clear (c, s1, n1); if (n2 > 0) ring.clear (c, s2, n2); continue; }
            ring.copyFrom (c, s1, x, n1);
            if (n2 > 0) ring.copyFrom (c, s2, x + n1, n2);
            if ((size_t) c < lowpass.size()) // in place, in time order (no allocation)
                for (auto& f : lowpass[(size_t) c]) { f.processSamples (ring.getWritePointer (c, s1), n1); if (n2 > 0) f.processSamples (ring.getWritePointer (c, s2), n2); }
        }
        fifo.finishedWrite (n1 + n2);
    }
    void audioDeviceIOCallbackWithContext (const float* const* in, int numIn, float* const* outs, int numOut, int n, const AudioIODeviceCallbackContext&) override
    {
        write (in, numIn, n);
        for (int c = 0; c < numOut; ++c) if (outs[c] != nullptr) FloatVectorOperations::clear (outs[c], n);
    }
    void audioDeviceAboutToStart (AudioIODevice*) override {}
    void audioDeviceStopped() override {}

    // ----- the engine's audio thread: n frames at the engine's clock into out (its channels: ours). Starts once the FIFO
    // holds its target; an underrun is silence and a new start (counted).
    void read (AudioBuffer<float>& out, int n, bool hold)
    {
        age += n;
        const int tgt = target (n);
        int ready = fifo.getNumReady();
        if (! primed)
        {
            out.clear (0, n);
            if (ready < tgt) return;
            fifo.finishedRead (ready - tgt); // start exactly at the target: a ratio held at its limit couldn't bring an excess down
            primed = true; avg = slow = tgt; pos = 0; // integ kept: the clocks' learned offset outlives an underrun (re-learning it would drift)
            return;
        }
        if (const int k = nudge.exchange (0); k > 0) pause = k;
        else if (k < 0) { fifo.finishedRead (jmin (-k, ready)); ready = fifo.getNumReady(); }
        if (pause > 0) { pause -= n; out.clear (0, n); return; }
        if (ready > tgt + 2 * block + (int) ((n + 480) * base) + margin) { fifo.finishedRead (ready - tgt); ready = tgt; avg = slow = tgt; ++overruns; } // the engine stopped a while (a reopen): catch up now, the 0.1% drift steer would take minutes
        avg += (ready - avg) * jmin (1.0, n / 4800.0); // ~100 ms: the blocks' jitter averaged out
        slow += (ready - slow) * jmin (1.0, n / 48000.0); // ~1 s: when the fill is really back (the hold's release)
        const double e = avg - tgt, es = slow - tgt;
        // PI: settles at the target, not beside it. Anti-windup (owner: no drifts): off target (a stall, a burst, a lost
        // buffer) only the fast part steers the fill home, at most 0.1% a side; the slow part (the clocks' learned offset)
        // waits from 64 frames off (about where the fast part saturates: (0.1% ± the offset) / 2e-5 is 25-75) until the fill
        // crosses back over the target (or sits within 16 frames for 2 s; both on a 1 s average, so a block's sawtooth
        // can't release it early), else it winds up
        // on the slow way back and overshoots (macOS CI: pinned at its limit, the fill gliding). At most 0.02% a second.
        if (std::abs (e) > 64) { held = e > 0 ? 1 : -1; nearFor = 0; slow = avg; }
        else if (held != 0 && (held * es <= 0 || (nearFor += n) > 2 * 48000)) held = 0; // crossed back, or 2 s within 64 frames: the fast part has settled it
        if (held == 0) integ = jlimit (-MAX_DEV, MAX_DEV, integ + jlimit (-2e-4 * n / 48000.0, 2e-4 * n / 48000.0, 1e-10 * e * n));
        ratio = base * (1.0 + jlimit (-MAX_DEV, MAX_DEV, integ + 2e-5 * e)); // its rate's, steered: the steer locks the long-term rate
        const int need = (int) (pos + (n - 1) * ratio) + 3;
        if (ready < need)
        {
            out.clear (0, n); ++underruns; primed = false;
            if (age - burstAt > SETTLE) { burstAt = age; burst = 0; } // a new 10 s window
            const bool settling = age < SETTLE, struggling = ++burst >= 3;
            if (! hold && (settling || struggling)) { margin = jmin (2 * margin.load(), marginMax); burst = 0; }
            return;
        }
        int s1, n1, s2, n2;
        fifo.prepareToRead (need, s1, n1, s2, n2);
        for (int c = 0; c < channels; ++c)
        {
            const auto* a = ring.getReadPointer (c);
            auto* o = out.getWritePointer (c);
            for (int i = 0; i < n; ++i)
            {
                const double x = pos + i * ratio;
                const int k = (int) x;
                const float f = (float) (x - k);
                const auto at = [&] (int j) { return a[(s1 + j) & (RING - 1)]; }; // k - 1: the last sample read, still in the ring
                const float y0 = at (k - 1), y1 = at (k), y2 = at (k + 1), y3 = at (k + 2); // 4-point Hermite
                const float c1 = 0.5f * (y2 - y0), c2 = y0 - 2.5f * y1 + 2.0f * y2 - 0.5f * y3, c3 = 0.5f * (y3 - y0) + 1.5f * (y1 - y2);
                o[i] = ((c3 * f + c2) * f + c1) * f + y1;
            }
        }
        const double end = pos + n * ratio;
        const int used = (int) end;
        pos = end - used;
        fifo.finishedRead (used);
        fillNow = (float) avg; ratioNow = (float) (ratio / base); steerNow = (float) (1.0 + integ);
        framesIn += used; framesOut += n;
    }

private:
    bool primed = false;
    double pos = 0, avg = 0, slow = 0, integ = 0, ratio = 1; // the engine's audio thread only
    static constexpr int64 SETTLE = 10 * 48000; // the first 10 s after open; also the window for "struggling"
    int64 age = 0, burstAt = 0, nearFor = 0; // samples the engine has asked for since open; the current window's start; the fill near its target while held
    int held = 0, pause = 0; // the steer's slow part held (the side the fill left on: 1 above, -1 below); auxNudge's pause left
    int burst = 0; // underruns in it
};

// ---------- the jam room: a multitrack player and a take recorder
// The timeline is tracks of clips, every position in 48 kHz samples: a clip plays its file from `in` for `length`
// samples at timeline `start`. A streaming thread reads every clip ahead of the playhead (decoding, and resampling other
// rates to 48 kHz) into one lock-free FIFO with a stereo pair per track; the audio thread only reads that FIFO and mixes
// it (gain, pan, mute, solo are atomics: no reload). Both follow the same playhead (and loop), so if the disk falls
// behind, the audio thread plays silence and later skips what it missed: the timeline never slips. Takes go from the
// callback to disk through JUCE's ThreadedWriter (its own lock-free FIFO and writer thread).
struct JamClip
{
    std::unique_ptr<AudioFormatReader> reader;
    std::unique_ptr<AudioFormatReaderSource> source; // only for files not at 48 kHz: read through the resampler
    std::unique_ptr<ResamplingAudioSource> resampler;
    int64 start = 0, in = 0, length = 0, next = -1; // timeline start, offset into the file, length; where the resampler is
    int64 fadeIn = 0, fadeOut = 0; // linear ramps: sample u of the clip plays at u / fadeIn, the r-th from its end at r / fadeOut
    float gain = 1;
    bool dry = false; // streams into its track's dry pair (a jam-input strip's), not the track bus
};

// One copy of a jam track's EQ (the page's track eq, the same as a browser strip's: rtc.js eqNodes): the built-in EQ (its
// bands glide 20 ms) after a Butterworth high-pass (off, 80 or 120 Hz). Its own filter state, so a track has two: its bus
// and its dry pair each run one over their own samples.
struct TrackEq
{
    TrackEq()
    {
        eq.prepareToPlay (48000, 512); // here, on the message thread: every allocation of the EQ and the high-pass
        *hp[0].coefficients = dsp::IIR::ArrayCoefficients<float>::makeHighPass (48000.0, 80.0f);
        hp[1].coefficients = hp[0].coefficients;
        for (auto& f : hp) f.reset();
    }
    PfEq eq;
    dsp::IIR::Filter<float> hp[2];
    int hpNow = 0; // the audio thread's
    void run (float* x, float* y, int n, int want) // the audio thread: arithmetic only (the coefficients keep their size)
    {
        if (want != hpNow)
        {
            if (want > 0 && hpNow == 0) for (auto& f : hp) f.reset(); // from off: no stale state (80 <-> 120 keeps it: no step)
            hpNow = want;
            if (want > 0) *hp[0].coefficients = dsp::IIR::ArrayCoefficients<float>::makeHighPass (48000.0, (float) want);
        }
        if (hpNow > 0)
            for (int i = 0; i < n; ++i) { x[i] = hp[0].processSample (x[i]); y[i] = hp[1].processSample (y[i]); }
        eq.run (x, y, n);
    }
};

struct JamTrack
{
    std::vector<std::unique_ptr<JamClip>> clips;
    int dry = -1; // the ring channel of its dry pair's left side (setTracks), or none
    std::atomic<float> gain { 1 }, pan { 0 };
    std::atomic<bool> mute { false }, solo { false }, stereo { true };
    std::atomic<unsigned> seq { 0 }; // odd while jam.mix stores the atomics above: the audio thread then keeps last block's (#572)
    float l = 1, r = 1; // the audio thread's gains in the last block (ramped to the new ones over a block)
    // Its EQ, before the mix: in place on its ring for the bus (eq[0]), on the strip's copy for the dry pair (eq[1], Jam::dry),
    // so a track sounds the same from either. jam.load / jam.mix set both (PfEq's parameters and hpHz are atomics). eqOn
    // latches once a band leaves flat, so going flat glides, never steps.
    TrackEq eq[2];
    std::atomic<int> hpHz { 0 };
    std::atomic<bool> eqOn { false };
    void runEq (int k, float* x, float* y, int n) { eq[k].run (x, y, n, hpHz); }
};

// A jam track's eq {low, mid, high: -12 to 12 dB, freq: 40 to 10000 Hz, hp: 0 (off), 80 or 120 Hz} (main sends it whole) onto it
static String trackEq (JamTrack& t, const var& e)
{
    if (! e.isObject()) return "eq must be an object";
    for (auto* k : { "low", "mid", "high" }) if (! num (e[k], -12, 12)) return "eq's bands are -12 to 12 dB";
    if (! num (e["freq"], 40, 10000)) return "eq's freq is 40 to 10000 Hz";
    const int hp = num (e["hp"], 0, 120, true) ? (int) e["hp"] : -1;
    if (hp != 0 && hp != 80 && hp != 120) return "eq's hp is 0, 80 or 120";
    const float low = e["low"], mid = e["mid"], high = e["high"];
    for (auto& q : t.eq) { *q.eq.low = low; *q.eq.mid = mid; *q.eq.high = high; *q.eq.freq = (float) e["freq"]; }
    t.hpHz = hp;
    if (low != 0 || mid != 0 || high != 0 || hp != 0) t.eqOn = true;
    return {};
}

class Jam final : private Thread
{
public:
    static constexpr int MAX_TRACKS = 16, RING = 1 << 16, CHUNK = 1024; // RING: ~1.4 s read ahead
    static constexpr float GAIN_MAX = 2; // a track's gain (linear): main's limit, the page's
    using Tracks = std::vector<std::unique_ptr<JamTrack>>;

    explicit Jam (CriticalSection& l) : Thread ("pf-jam"), audioLock (l)
    {
        for (int i = 0; i < CLICK; ++i) // the click: a decaying sine (1 ms), higher and louder on beat 1
        {
            const double e = std::exp (-i / 48.0), w = MathConstants<double>::twoPi * i / 48000.0;
            accent[i] = (float) (e * std::cos (2000 * w));
            tick[i] = (float) (0.6 * e * std::cos (1000 * w));
        }
        startThread (Thread::Priority::high);
        // shortcut: the take's disk writes share one high-priority thread; a polling writer with its own FIFO if dropouts show while recording
        writerThread.startThread (Thread::Priority::high);
    }
    ~Jam() override { finishing.clear(); stopThread (2000); } // a quit waits for the FLACs (an async's future waits as it goes; a kill keeps the WAVs)

    // ----- message thread. Lock order: the stream lock (held by the streaming thread while it reads a chunk), then the
    // audio lock (the callback only try-locks it: a busy lock = one silent block).
    Tracks setTracks (Tracks t) // returns the old ones, to free after both threads let go of them
    {
        int ch = 2 * (int) t.size(); // the dry pairs after the tracks' own, only for tracks with a dry clip
        for (auto& x : t)
            if (std::any_of (x->clips.begin(), x->clips.end(), [] (auto& c) { return c->dry; })) { x->dry = ch; ch += 2; }
        AudioBuffer<float> grown; // allocated here, swapped in under the locks, the old one freed after them
        if (ch > ring.getNumChannels()) grown.setSize (ch, RING);
        const ScopedLock s (streamLock);
        const ScopedLock a (audioLock);
        if (grown.getNumChannels() > 0) std::swap (ring, grown);
        std::swap (tracks, t);
        playing = false;
        resetAt (countLeft > 0 ? countTo : playhead.load()); // during a count-in: the record point, not a pre-roll position
        return t;
    }
    void seek (int64 pos) { const ScopedLock s (streamLock); const ScopedLock a (audioLock); resetAt (pos); }
    void setLoop (int64 start, int64 end) { const ScopedLock s (streamLock); const ScopedLock a (audioLock); loopStart = start; loopEnd = end; resetAt (countLeft > 0 ? countTo : playhead.load()); }
    void play() { if (playing) return; cue(); playing = true; }
    // A take per strip: its processed stereo (after the rack, before the fader) to file, and beside it (dryPath, if asked) its dry
    // stereo: the input after the trim, before the rack (mix mode re-amps it, #474), from the same sample.
    struct Arm { Strip* strip; File file; bool dry = false, withDry = false; }; // withDry: also record its dry take
    static File dryPath (const File& f) { return f.getSiblingFile (f.getFileNameWithoutExtension() + "-dry" + f.getFileExtension()); }
    // adjust: signed samples added to the latency compensation (converters the driver doesn't count)
    String arm (std::vector<Arm> list, int adjust)
    {
        if (recording) return "recording";
        disarm();
        const size_t wet = list.size();
        for (size_t i = 0; i < wet; ++i) if (list[i].withDry) list.push_back ({ list[i].strip, dryPath (list[i].file), true }); // after every wet one
        Array<File> paths;
        for (auto& a : list)
        {
            const auto& f = a.file;
            for (auto& g : f.hasFileExtension ("flac") ? Array<File> { f, recPath (f), partPath (f) } : Array<File> { f })
            {
                if (paths.contains (g)) return "each take needs its own file";
                if (g.exists()) return g.getFullPathName() + " already exists"; // never overwrite (or later delete) someone's file
                paths.add (g);
            }
        }
        for (auto& a : list)
        {
            auto& t = takes.emplace_back();
            t.strip = a.strip;
            t.file = a.file;
            t.dry = a.dry;
            if (a.file.hasFileExtension ("flac")) t.count = std::make_unique<FlacCount> (partPath (a.file));
            if (t.count == nullptr || t.count->w != nullptr) t.w = writer (a.file, 2);
            if (t.w == nullptr) { disarm(); return "can't write " + a.file.getFullPathName() + " (.wav: 32-bit float, .flac: 24-bit)"; }
            if (t.count != nullptr) t.w->setDataReceiver (t.count.get());
        }
        armAdjust = adjust;
        return {};
    }
    void disarm()
    {
        if (recording) return;
        for (auto& t : takes) // armed, never recorded: delete the empty files we made (only those)
        {
            const bool wav = t.w != nullptr, flac = t.count != nullptr && t.count->w != nullptr;
            t.w = nullptr;
            t.count = nullptr;
            if (wav) recPath (t.file).deleteFile();
            if (flac) partPath (t.file).deleteFile();
        }
        takes.clear();
    }
    bool armed (const Strip* s) const { for (auto& t : takes) if (t.strip == s) return true; return false; }
    // Starts recording now (and playing, from the playhead, if stopped). device: what a strip's input lags the playhead
    // by (driver in + out, or the aux path); a processed take also by its strip's plug-ins.
    String record (const std::function<int (const Strip&)>& device)
    {
        if (takes.empty()) return "arm a take first";
        if (recording) return {};
        if (! playing) cue();
        // a jam-input strip lags nothing: its input is read ahead by its rack's latency (dry clips), so no device or Recording
        // offset, and its dry take (before the rack) is that far early; any other's dry take is before the plug-ins
        for (auto& t : takes)
            t.latency = t.strip->in0 >= JAM_BASE ? (t.dry ? -t.strip->latency() : 0) : device (*t.strip) + (t.dry ? 0 : t.strip->latency()) + armAdjust;
        const ScopedLock a (audioLock);
        // the first recorded sample is the one played at the record point: after the count-in, else the next block
        recStart = countLeft > 0 ? countTo : playhead.load(); recorded = 0; dropped = 0; underrunsAtStart = underruns;
        playing = recording = true;
        return {};
    }
    // Stops recording (playing on) and closes the files; a thread then finishes the FLAC takes and emits take.done (the
    // takes as clips for the timeline), so the command answers at once even with 16 takes. Nothing if not recording.
    void punchOut()
    {
        if (! recording) return;
        { const ScopedLock a (audioLock); recording = false; }
        for (auto& t : takes) t.w = nullptr; // flush what's left and close the files
        const auto clip = [this] (const File& f, int64 latency)
        {
            // file sample k was recorded with the playhead at q(k) (recStart + k, wrapping at the loop's end) and answers
            // what was played `latency` samples earlier, q(k - latency): so each pass starts `latency` after its wrap in
            // the file. The first pass skips what lies before the timeline (or the loop, recording inside it).
            const bool looped = loopEnd > loopStart && recStart < loopEnd;
            const int64 len = loopEnd - loopStart, start = recStart - latency;
            const int64 in = jmax<int64> (0, (looped && recStart >= loopStart ? loopStart : 0) - start);
            Array<var> passes;
            const auto pass = [&] (int64 from, int64 at, int64 to)
            {
                if (from < 0) { at -= from; from = 0; } // a negative adjust, or a jam-input strip's dry take: a pass can begin before the file
                if (to > from) passes.add (object ({ { "in", from }, { "start", at }, { "length", to - from } }));
            };
            int64 b = looped ? loopEnd - recStart + latency : recorded.load(); // the first wrap, in the file
            pass (in, start + in, jmin (b, recorded.load()));
            for (; b < recorded; b += len) pass (b, loopStart, jmin (b + len, recorded.load()));
            if (passes.size() > 1 && (int64) passes.getLast()["length"] < 12000) passes.removeLast(); // a last pass under 0.25 s
            return object ({ { "file", f.getFullPathName() }, { "latencySamples", latency }, { "passes", passes } });
        };
        Array<var> list;
        struct Done { var clip; File file; std::unique_ptr<FlacCount> flac; };
        std::vector<Done> files; // each clip, its file and live FLAC, finished by the thread (the writers are gone: only it has them)
        for (auto& t : takes)
        {
            auto c = clip (t.file, t.latency);
            files.push_back ({ c, t.file, std::move (t.count) });
            if (t.dry) { for (auto& w : list) if (w["strip"] == var (t.strip->id)) w.getDynamicObject()->setProperty ("dry", c); continue; } // the wet ones come first
            c.getDynamicObject()->setProperty ("strip", t.strip->id);
            list.add (c);
        }
        takes.clear();
        // the first take's fields at the top (what a single take always said), every take in `takes`
        auto v = var (list[0].getDynamicObject()->clone().release());
        auto* o = v.getDynamicObject();
        o->removeProperty ("strip");
        o->removeProperty ("dry"); // a copy the finishing thread wouldn't update: only in takes
        o->setProperty ("event", "take.done");
        o->setProperty ("dropped", dropped.load()); // > 0: the disk fell behind and the takes have gaps (not in time after them)
        o->setProperty ("underruns", underruns - underrunsAtStart); // the timeline had gaps while recording (the takes are still in place)
        o->setProperty ("takes", list);
        std::erase_if (finishing, [] (auto& f) { return f.wait_for (std::chrono::seconds (0)) == std::future_status::ready; }); // the earlier punch-outs' that are done
        finishing.push_back (std::async (std::launch::async, [v, done = std::move (files)]
        {
            for (auto& [c, f, flac] : done)
            {
                const bool live = flac != nullptr && flac->close();
                if (flac != nullptr && ! live) partPath (f).deleteFile(); // ours, not whole: convert the WAV instead
                c.getDynamicObject()->setProperty ("file", finish (f, live).getFullPathName());
            }
            v.getDynamicObject()->setProperty ("file", v["takes"][0]["file"]); // the top copy's file, as finished
            emit (v);
        }));
    }
    void stop()
    {
        punchOut();
        playing = false;
        if (countLeft > 0) seek (countTo); // stopped during the count-in: back at the record point
    }

    bool loaded() const { return ! tracks.empty() || playing; }
    bool isRecording() const { return recording; }
    bool isArmed() const { return ! takes.empty(); }
    int numTracks() const { return (int) tracks.size(); }
    JamTrack* track (int i) { return i >= 0 && i < (int) tracks.size() ? tracks[(size_t) i].get() : nullptr; }
    var info()
    {
        int64 bytes = 0, encoded = recorded; // the biggest FLAC take so far, and the samples every one has encoded
        for (auto& t : takes) if (t.count != nullptr && ! t.dry) { bytes = jmax (bytes, t.count->bytes.load()); encoded = jmin (encoded, t.count->samples.load()); }
        return object ({ { "pos", playhead.load() }, { "playing", playing.load() }, { "recording", recording.load() }, { "recorded", recorded.load() },
                         { "bytes", bytes }, { "encoded", encoded }, { "armed", isArmed() },
                         { "tracks", numTracks() }, { "underruns", underruns.load() }, { "counting", countLeft > 0 },
                         { "loop", loopEnd > loopStart ? object ({ { "start", loopStart }, { "end", loopEnd } }) : var() },
                         { "tempo", object ({ { "bpm", bpm.load() }, { "beats", beats.load() }, { "click", click.load() },
                                              { "level", level.load() }, { "countIn", countIn.load() } }) } });
    }

    // The metronome: a beat grid from timeline sample 0, clicked on the monitor outputs only (App checks the ranges).
    std::atomic<double> bpm { 120 };
    std::atomic<int> beats { 4 }, countIn { 0 }; // countIn: bars before the record (or play) point, from a stop
    std::atomic<bool> click { false };
    std::atomic<float> level { 0.5f };

    // ----- audio thread, under the engine's lock
    // A jam-input strip's input, before play() consumes the block: track t's dry pair, `ahead` samples (its rack's latency)
    // past the timeline's next sample, so the rack's output lines up with the track bus. The FIFO holds the timeline in
    // playhead order (loop wraps too): this only peeks into it. Silence while stopped, or where it isn't read yet.
    void dry (int t, int ahead, AudioBuffer<float>& out, int n)
    {
        auto* tr = track (t);
        if (! playing || tr == nullptr || tr->dry < 0) return;
        const int ready = fifo.getNumReady();
        const int64 from = owed + ahead; // owed: what play() skips first
        const int k = (int) jlimit<int64> (0, n, ready - from);
        if (k == 0) return;
        int s1, n1, s2, n2;
        fifo.prepareToRead (ready, s1, n1, s2, n2); // where reading starts; nothing consumed
        for (int c = 0; c < 2; ++c)
        {
            const auto* a = ring.getReadPointer (tr->dry + c);
            auto* o = out.getWritePointer (c);
            for (int i = 0; i < k; ++i) o[i] = a[(s1 + from + i) & (RING - 1)];
        }
        // as the bus does (play): the track's EQ, then a mono track's (L + R) / 2; not its fader, pan, mute or solo (the strip's are)
        auto* L = out.getWritePointer (0);
        auto* R = out.getWritePointer (1);
        if (tr->eqOn) tr->runEq (1, L, R, k);
        if (! tr->stereo) for (int i = 0; i < k; ++i) L[i] = R[i] = 0.5f * (L[i] + R[i]);
    }
    // The timeline's next n samples, mixed and added into out (the track bus), and the metronome into click.
    void play (AudioBuffer<float>& out, float* clickOut, int n)
    {
        if (! playing) return;
        metronome (clickOut, n);
        if (! tracks.empty())
        {
            int s1, n1, s2, n2;
            if (owed > 0) // missed earlier (the disk was late): skip it, so the timeline stays in place
            {
                fifo.prepareToRead ((int) jmin<int64> (owed, fifo.getNumReady()), s1, n1, s2, n2);
                fifo.finishedRead (n1 + n2);
                owed -= n1 + n2;
            }
            fifo.prepareToRead (n, s1, n1, s2, n2);
            const int got = n1 + n2;
            if (got < n) { owed += n - got; ++underruns; }
            bool solo = false;
            for (auto& t : tracks) solo = solo || t->solo;
            auto* L = out.getWritePointer (0);
            auto* R = out.getWritePointer (1);
            for (size_t t = 0; t < tracks.size(); ++t)
            {
                auto& tr = *tracks[t];
                // pan: a balance (centre: unity on both sides); a mono track is (L + R) / 2 first
                // read whole, as a strip's mix (#530, #572): one caught mid-store keeps last block's gains
                const unsigned seq = tr.seq;
                const auto lr = balance (tr.mute || (solo && ! tr.solo) ? 0.0f : tr.gain.load(), tr.pan);
                const auto [gl, gr] = (seq & 1) != 0 || tr.seq != seq ? std::array<float, 2> { tr.l, tr.r } : lr;
                const bool mono = ! tr.stereo;
                auto* a = const_cast<float*> (ring.getReadPointer ((int) (2 * t))); // not getWritePointer: it writes isClear, which the streaming thread's copyFrom writes too
                auto* b = const_cast<float*> (ring.getReadPointer ((int) (2 * t + 1)));
                if (tr.eqOn) // in place: this read is the ring's last (finishedRead below)
                {
                    tr.runEq (0, a + s1, b + s1, n1);
                    if (n2 > 0) tr.runEq (0, a + s2, b + s2, n2);
                }
                for (int i = 0; i < got; ++i)
                {
                    const int j = i < n1 ? s1 + i : s2 + i - n1;
                    float x = a[j], y = b[j];
                    if (mono) x = y = 0.5f * (x + y);
                    L[i] += x * ramp (tr.l, gl, i, n);
                    R[i] += y * ramp (tr.r, gr, i, n);
                }
                tr.l = gl; tr.r = gr;
            }
            fifo.finishedRead (got);
        }
        const int64 p = playhead + n;
        playhead = loopEnd > loopStart && playhead < loopEnd && p >= loopEnd ? loopStart + (p - loopEnd) : p;
        countLeft = jmax<int64> (0, countLeft - n);
    }
    // Each sample's click from its timeline position (not a running count: exact across seeks and loop wraps). During a
    // count-in it clicks even with the click off.
    void metronome (float* c, int n)
    {
        const bool on = click;
        const int last = on ? n : (int) jmin<int64> (n, countLeft);
        const double spb = 2880000.0 / bpm; // samples per beat
        const int bar = beats;
        const float lv = level;
        const bool wraps = loopEnd > loopStart && playhead < loopEnd;
        const auto beat = [spb] (int64 k) { return (int64) std::llround ((double) k * spb); };
        for (int i = 0; i < last; ++i)
        {
            int64 q = playhead + i;
            if (wraps && q >= loopEnd) q = loopStart + (q - loopEnd);
            auto k = (int64) std::floor ((double) q / spb);
            if (beat (k) > q) --k; else if (beat (k + 1) <= q) ++k;
            const int64 age = q - beat (k);
            if (age < CLICK) c[i] += lv * (((k % bar) + bar) % bar == 0 ? accent : tick)[age];
        }
    }
    // The takes, while recording: each armed strip's processed stereo (pre-fader), all from the same sample.
    void capture (int n)
    {
        if (! recording) return;
        const int skip = (int) jmin<int64> (n, countLeft); // still counting in: from the record point on
        if (skip == n) return;
        for (auto& t : takes) if (! t.dry) put (t, t.strip->work, skip, n);
        recorded += n - skip;
    }
    // A strip's dry takes (its input before the rack, in): called in the strip's turn of the same block as capture.
    void captureDry (const Strip& s, const AudioBuffer<float>& in, int n)
    {
        if (! recording) return;
        const int skip = (int) jmin<int64> (n, countLeft);
        if (skip == n) return;
        for (auto& t : takes) if (t.dry && t.strip == &s) put (t, in, skip, n);
    }

private:
    struct Take;
    void put (Take& t, const AudioBuffer<float>& b, int skip, int n)
    {
        const float* p[] = { b.getReadPointer (0, skip), b.getReadPointer (1, skip) };
        if (! t.w->write (p, n - skip)) dropped += n - skip;
    }
    void resetAt (int64 pos) { fifo.reset(); fill = playhead = pos; owed = 0; countLeft = 0; } // under both locks

    // From a stop: the count-in's bars before the playhead (the timeline is silent before 0), with the read-ahead filled
    // (up to 2 s): playing earlier would start with a gap
    void cue()
    {
        const int64 at = playhead;
        int64 pre = countIn > 0 ? std::llround (countIn * beats * 2880000.0 / bpm) : 0;
        if (loopEnd > loopStart && at >= loopEnd) pre = jmin (pre, at - loopEnd); // past the loop: a count-in never wraps
        seek (at - pre);
        for (int i = 0; i < 400 && ! tracks.empty() && fifo.getNumReady() < RING / 4; ++i) Thread::sleep (5);
        countLeft = pre; countTo = at;
    }

public: // the take files, also render's
    // A take always records to a WAV, whose header is rewritten every second, so a crash keeps all but the last second
    // (FLAC can't be flushed): a .flac take records to <name>.flac.wav, and beside it to <name>.part.flac (FlacCount),
    // renamed to <name>.flac at punch-out. A crash leaves the WAV and a half part (main deletes it: native-host.ts strand).
    static File recPath (const File& f) { return f.hasFileExtension ("flac") ? f.getSiblingFile (f.getFileName() + ".wav") : f; }
    static File partPath (const File& f) { return f.getSiblingFile (f.getFileNameWithoutExtension() + ".part.flac"); }
    static AudioFormatWriterOptions options (bool flac, int channels) // .wav: 32-bit float, .flac: 24-bit
    {
        return AudioFormatWriterOptions{}.withSampleRate (48000).withNumChannels (channels).withBitsPerSample (flac ? 24 : 32)
            .withSampleFormat (flac ? AudioFormatWriterOptions::SampleFormat::integral : AudioFormatWriterOptions::SampleFormat::floatingPoint);
    }
    static std::unique_ptr<AudioFormatWriter> fileWriter (const File& f, int channels) // a new file (.wav: 32-bit float, .flac: 24-bit)
    {
        const bool flac = f.hasFileExtension ("flac");
        if (! (flac || f.hasFileExtension ("wav")) || f.exists()) return {};
        std::unique_ptr<OutputStream> os = std::make_unique<FileOutputStream> (f);
        if (static_cast<FileOutputStream&> (*os).failedToOpen()) return {};
        auto w = flac ? FlacAudioFormat().createWriterFor (os, options (true, channels)) : WavAudioFormat().createWriterFor (os, options (false, channels));
        if (w == nullptr) f.deleteFile(); // ours: just made
        return w;
    }
    std::unique_ptr<AudioFormatWriter::ThreadedWriter> writer (const File& f, int channels)
    {
        auto w = fileWriter (recPath (f), channels);
        if (w == nullptr) return {};
        auto t = std::make_unique<AudioFormatWriter::ThreadedWriter> (w.release(), writerThread, 2 * 48000); // 2 s of slack for the disk
        t->setFlushInterval (48000);
        return t;
    }
    // The finished take's file: a .flac take's complete <name>.part.flac (live: written while recording), else converted
    // from its WAV into it; renamed to f, then the WAV goes. The WAV if that fails. Renamed only when complete, so a kill
    // mid-way leaves the WAV whole and no half FLAC at f.
    static File finish (const File& f, bool live = false)
    {
        const auto wav = recPath (f);
        if (wav == f) return f;
        const auto part = partPath (f);
        if (! live)
        {
            std::unique_ptr<AudioFormatReader> r (WavAudioFormat().createReaderFor (wav.createInputStream().release(), true));
            auto w = r ? fileWriter (part, (int) r->numChannels) : nullptr; // null if part exists: not ours, untouched
            if (w == nullptr) return wav;
            if (! w->writeFromAudioReader (*r, 0, -1)) { w = nullptr; part.deleteFile(); return wav; }
        } // the FLAC is complete once its writer is gone
        if (f.exists() || ! part.moveFileTo (f)) { part.deleteFile(); return wav; } // f appeared meanwhile: not ours, untouched
        wav.deleteFile();
        return f;
    }

private:

    // ----- the streaming thread: the next chunk of every track into the FIFO, in the playhead's order (loop included)
    void run() override
    {
        AudioBuffer<float> mix (4 * MAX_TRACKS, CHUNK), tmp (2, CHUNK); // each track's pair, and its dry pair
        while (! threadShouldExit())
        {
            {
                const ScopedLock s (streamLock);
                if (! tracks.empty() && fifo.getFreeSpace() >= CHUNK) { render (mix, tmp); continue; }
            }
            wait (5);
        }
    }
    void render (AudioBuffer<float>& mix, AudioBuffer<float>& tmp)
    {
        const int nt = (int) tracks.size();
        const int64 pos = fill;
        const int len = loopEnd > loopStart && pos < loopEnd ? (int) jmin<int64> (CHUNK, loopEnd - pos) : CHUNK;
        int used = 2 * nt; // ring channels: the tracks' pairs, then the dry ones
        for (auto& x : tracks) used = jmax (used, x->dry + 2);
        for (int ch = 0; ch < used; ++ch) mix.clear (ch, 0, len);
        for (int t = 0; t < nt; ++t)
            for (auto& c : tracks[(size_t) t]->clips)
            {
                const int64 a = jmax (pos, c->start), b = jmin (pos + len, c->start + c->length);
                if (a >= b) continue;
                const int k = (int) (b - a);
                if (c->resampler == nullptr) c->reader->read (&tmp, 0, k, c->in + a - c->start, true, true); // a mono file on both sides
                else
                {
                    if (c->next != a)
                    {
                        c->source->setNextReadPosition ((int64) std::llround ((double) (c->in + a - c->start) * c->reader->sampleRate / 48000.0));
                        c->resampler->flushBuffers();
                    }
                    AudioSourceChannelInfo info (&tmp, 0, k);
                    c->resampler->getNextAudioBlock (info);
                    c->next = b;
                }
                if (c->gain != 1.0f || c->fadeIn > 0 || c->fadeOut > 0)
                    for (int i = 0; i < k; ++i)
                    {
                        const int64 u = a + i - c->start, r = c->start + c->length - (a + i);
                        float g = c->gain;
                        if (u < c->fadeIn) g *= (float) u / (float) c->fadeIn;
                        if (r < c->fadeOut) g *= (float) r / (float) c->fadeOut;
                        for (int ch = 0; ch < 2; ++ch) tmp.getWritePointer (ch)[i] *= g;
                    }
                const int to = c->dry ? tracks[(size_t) t]->dry : 2 * t;
                for (int ch = 0; ch < 2; ++ch) mix.addFrom (to + ch, (int) (a - pos), tmp, ch, 0, k);
            }
        int s1, n1, s2, n2;
        fifo.prepareToWrite (len, s1, n1, s2, n2);
        for (int ch = 0; ch < used; ++ch)
        {
            ring.copyFrom (ch, s1, mix, ch, 0, n1);
            if (n2 > 0) ring.copyFrom (ch, s2, mix, ch, n1, n2);
        }
        fifo.finishedWrite (n1 + n2);
        fill = pos + len == loopEnd && loopEnd > loopStart ? loopStart : pos + len;
    }

    CriticalSection& audioLock;
    CriticalSection streamLock;
    Tracks tracks;
    AbstractFifo fifo { RING };
    AudioBuffer<float> ring { 2 * MAX_TRACKS, RING };
    int64 fill = 0, owed = 0, loopStart = 0, loopEnd = 0;
    std::atomic<int64> playhead { 0 }, countLeft { 0 }; // countLeft: samples of count-in still to play
    int64 countTo = 0; // where the count-in ends (the record point)
    static constexpr int CLICK = 240; // 5 ms
    float accent[CLICK], tick[CLICK];
    std::atomic<bool> playing { false }, recording { false };
    std::atomic<int> underruns { 0 }, dropped { 0 };
    int underrunsAtStart = 0;
    int64 recStart = 0;
    std::atomic<int64> recorded { 0 }; // the take's samples so far (jam.state, the page's file cap)
    int armAdjust = 0;
    TimeSliceThread writerThread { "pf-take" }; // before the writers: they flush into it as they go
    // A FLAC take, live: each block its WAV gets (on the writer thread, never the audio thread) also encoded to its
    // <name>.part.flac, counting the bytes for the page's file cap. bytes: up to `samples` (less FLAC's last block).
    // ok: every write went through; read by close() only after the ThreadedWriter is gone (no writer thread then).
    struct FlacCount : AudioFormatWriter::ThreadedWriter::IncomingDataReceiver
    {
        struct Counter : OutputStream
        {
            FlacCount& c;
            FileOutputStream out;
            Counter (FlacCount& x, const File& f) : c (x), out (f) {}
            ~Counter() override { out.flush(); if (out.getStatus().failed()) c.ok = false; } // the last of the file
            bool write (const void* d, size_t size) override
            {
                if (! out.write (d, size)) { c.ok = false; return false; }
                if (out.getPosition() > c.bytes) c.bytes = out.getPosition();
                return true;
            }
            int64 getPosition() override { return out.getPosition(); }
            bool setPosition (int64 p) override { if (out.setPosition (p)) return true; c.ok = false; return false; } // the header, rewritten at the end
            void flush() override { out.flush(); }
        };
        std::atomic<int64> bytes { 0 }, samples { 0 };
        bool ok = true;
        std::unique_ptr<AudioFormatWriter> w; // null: the file couldn't be made (arm refuses the take)
        explicit FlacCount (const File& f)
        {
            if (f.exists()) return; // arm checked; never append to someone's file
            auto c = std::make_unique<Counter> (*this, f);
            if (c->out.failedToOpen()) return;
            std::unique_ptr<OutputStream> os = std::move (c);
            w = FlacAudioFormat().createWriterFor (os, options (true, 2));
            if (w == nullptr) f.deleteFile(); // ours: just made
        }
        bool close() { w = nullptr; return ok; } // finishes the FLAC: true if it's whole
        void reset (int, double, int64) override {}
        void addBlock (int64 start, const AudioBuffer<float>& b, int offset, int n) override
        {
            if (w != nullptr && ! w->writeFromAudioSampleBuffer (b, offset, n)) ok = false;
            samples = start + n;
        }
    };
    struct Take
    {
        Strip* strip = nullptr; // App refuses to remove an armed strip
        std::unique_ptr<FlacCount> count; // before w, so it outlives w's last flush
        std::unique_ptr<AudioFormatWriter::ThreadedWriter> w;
        File file;
        int64 latency = 0;
        bool dry = false; // the strip's input before its rack (Arm)
    };
    std::vector<Take> takes; // changed on the message thread only while not recording; the audio thread reads it only while recording
    std::vector<std::future<void>> finishing; // punch-outs converting and reporting; the finished ones are let go at the next punch-out
};

// ---------- the backing track: one file on the track bus, beside the jam timeline (track {load, play, seek, loop, volume})
// As the jam's: a reader thread (pf-track) decodes ahead (resampling other rates to 48 kHz) into a lock-free FIFO, and the
// audio thread only reads that FIFO. If the disk falls behind it plays silence (counted) and later skips what it missed,
// so the track keeps its place; it never waits on the reader (JUCE's BufferingAudioSource decodes under a lock its
// callback side takes: a slow disk read stalled the whole callback).
class Track final : private Thread
{
public:
    static constexpr int RING = 1 << 17, CHUNK = 1024; // RING: ~2.7 s read ahead
    explicit Track (CriticalSection& l) : Thread ("pf-track"), audioLock (l) { startThread (Thread::Priority::high); }
    ~Track() override { stopThread (2000); }

    // ----- message thread. Lock order as the jam's: the stream lock (held by the reader while it decodes a chunk), then
    // the audio lock (the callback only try-locks it: a busy lock = one silent block).
    void load (AudioFormatReader* r, bool loop) // takes the reader (null: unload); stopped, at the start
    {
        if (playing) { playing = false; for (int i = 0; i < 50 && wasOn; ++i) Thread::sleep (2); } // the old one's last block fades out first (no click)
        std::unique_ptr<AudioFormatReaderSource> src (r != nullptr ? new AudioFormatReaderSource (r, true) : nullptr);
        std::unique_ptr<ResamplingAudioSource> rs;
        if (r != nullptr && r->sampleRate != 48000.0)
        {
            rs = std::make_unique<ResamplingAudioSource> (src.get(), false, 2);
            rs->setResamplingRatio (r->sampleRate / 48000.0);
            rs->prepareToPlay (CHUNK, 48000.0);
        }
        if (src) src->setLooping (loop);
        const ScopedLock s (streamLock);
        const ScopedLock a (audioLock);
        std::swap (source, src); std::swap (resampler, rs); // the old ones are freed after the locks (rs before the src it reads)
        rate = r != nullptr ? r->sampleRate : 48000.0;
        dur = r != nullptr ? (double) r->lengthInSamples / rate : 0.0;
        length = std::llround (dur * 48000.0);
        looping = r != nullptr && loop;
        playing = false; wasOn = false;
        resetAt (0);
        notify(); // the reader sleeps while it has nothing to read
    }
    void start()
    {
        if (source == nullptr || playing) return;
        if (finished) seek (0); // played to the end: again from the start
        // the read-ahead holds the start: playing earlier would begin with a gap (the track would slip)
        for (int i = 0; i < 400 && ! eof && fifo.getNumReady() < 8192; ++i) Thread::sleep (5);
        playing = true;
    }
    void stop() { playing = false; } // the audio thread fades its last block out
    void seek (double s) { { const ScopedLock sl (streamLock); const ScopedLock a (audioLock); resetAt (std::llround (jlimit (0.0, dur, s) * 48000.0)); } notify(); }
    void setLooping (bool on)
    {
        const ScopedLock s (streamLock);
        if (source == nullptr || on == looping) return;
        if (! on)
        {
            source->setNextReadPosition (source->getNextReadPosition()); // its count of passes goes: the end is this pass's
            const ScopedLock a (audioLock);
            if (head + fifo.getNumReady() >= length) resetAt (head); // the read-ahead holds (or the reader is at) the next pass's start: read again from here
        }
        source->setLooping (on);
        looping = on; eof = false;
        notify();
    }
    bool loaded() const { return source != nullptr; }
    bool isPlaying() const { return playing; }
    bool isLooping() const { return looping; }
    double seconds() const { return dur; }
    double position() const { return (double) head.load() / 48000.0; }
    std::atomic<float> gain { 1 };
    std::atomic<int> underruns { 0 }; // blocks the reader didn't have ready (the disk fell behind)
    std::atomic<int> stall { 0 }; // pf-host.test.js only (trackStall): the reader sleeps this many ms in its next read

    // ----- audio thread, under the engine's lock: the next n samples added into out (stereo)
    void read (AudioBuffer<float>& out, int n)
    {
        const bool on = playing;
        if (source == nullptr || (! on && ! wasOn)) { lastGain = gain; return; } // stopped (its last block faded out)
        int s1, n1, s2, n2, skipped = 0;
        if (owed > 0) // missed earlier (the disk was late): skip it, so the track stays in place
        {
            fifo.prepareToRead ((int) jmin<int64> (owed, fifo.getNumReady()), s1, n1, s2, n2);
            skipped = n1 + n2;
            fifo.finishedRead (skipped);
            owed -= skipped;
        }
        const bool end = eof; // before the FIFO: the reader sets it only after its last chunk is in
        fifo.prepareToRead (n, s1, n1, s2, n2);
        const int got = n1 + n2;
        if (got < n && on)
        {
            if (end) { playing = false; finished = true; } // the end (no loop): stopped there
            else { owed += n - got; if (! refilling) ++underruns; } // right after a seek: not the disk's fault
        }
        if (got > 0) refilling = false;
        const float g0 = lastGain, g1 = gain;
        for (int c = 0; c < 2; ++c)
        {
            const auto* a = ring.getReadPointer (c);
            auto* o = out.getWritePointer (c);
            for (int i = 0; i < got; ++i)
                o[i] += a[i < n1 ? s1 + i : s2 + i - n1] * ramp (g0, g1, i, n) * (on ? 1.0f : ramp (1.0f, 0.0f, i, n)); // stopped: this block fades out
        }
        fifo.finishedRead (got);
        lastGain = g1; wasOn = on;
        const int64 h = head + got + skipped;
        head = looping && length > 0 ? h % length : h;
    }

private:
    void resetAt (int64 p) // under both locks
    {
        fifo.reset(); head = fill = p; owed = 0; eof = false; finished = false; refilling = true;
        if (source == nullptr) return;
        source->setNextReadPosition (std::llround ((double) p * rate / 48000.0));
        if (resampler) resampler->flushBuffers();
    }

    // ----- the reader thread: the next chunk into the FIFO, up to the end (or round the loop)
    void run() override
    {
        AudioBuffer<float> tmp (2, CHUNK);
        while (! threadShouldExit())
        {
            bool idle;
            {
                const ScopedLock s (streamLock);
                if (source != nullptr && ! eof && fifo.getFreeSpace() >= CHUNK) { readChunk (tmp); continue; }
                idle = source == nullptr || eof;
            }
            wait (idle ? -1 : 5); // nothing to read: asleep until a load, seek or loop wakes it (a notify before the wait isn't lost)
        }
    }
    void readChunk (AudioBuffer<float>& tmp)
    {
        if (const int ms = stall.exchange (0); ms > 0) Thread::sleep (ms); // tests: a disk that stops answering mid-read
        const int k = looping ? CHUNK : (int) jmin<int64> (CHUNK, length - fill);
        if (k <= 0) { eof = true; return; }
        AudioSourceChannelInfo info (&tmp, 0, k);
        if (resampler) resampler->getNextAudioBlock (info); else source->getNextAudioBlock (info); // a mono file on both sides
        int s1, n1, s2, n2;
        fifo.prepareToWrite (k, s1, n1, s2, n2);
        for (int c = 0; c < 2; ++c)
        {
            ring.copyFrom (c, s1, tmp, c, 0, n1);
            if (n2 > 0) ring.copyFrom (c, s2, tmp, c, n1, n2);
        }
        fifo.finishedWrite (n1 + n2);
        fill = looping && length > 0 ? (fill + k) % length : fill + k;
    }

    CriticalSection& audioLock;
    CriticalSection streamLock;
    std::unique_ptr<AudioFormatReaderSource> source; // swapped under both locks
    std::unique_ptr<ResamplingAudioSource> resampler; // files not at 48 kHz: the source through it
    double rate = 48000, dur = 0;
    int64 length = 0, fill = 0, owed = 0; // the file in 48 kHz samples; the reader's next (stream lock); the audio thread's skip
    AbstractFifo fifo { RING };
    AudioBuffer<float> ring { 2, RING };
    std::atomic<int64> head { 0 }; // the next sample played (48 kHz)
    std::atomic<bool> playing { false }, looping { false }, eof { false }, finished { false };
    std::atomic<bool> wasOn { false }; // the audio thread's: playing in the last block (load waits for its fade)
    bool refilling = false; // the audio thread's: the FIFO emptied by a seek, not read since
    float lastGain = 1;
};

class Engine final : public AudioIODeviceCallback, private Thread
{
public:
    explicit Engine (FILE* pcmOut) : Thread ("pf-feed"), out (pcmOut) { startThread (Thread::Priority::high); }
    ~Engine() override { stopClock(); stopThread (2000); }

    // A new chain (built and prepared on the message thread) goes on air under the lock; the audio thread skips one
    // block if it's busy. The old vector is freed by the caller, off the audio thread.
    void setChain (Strip& st, std::vector<Slot*> c)
    {
        int ch = 2;
        for (auto* s : c) ch = jmax (ch, s->plugin->getTotalNumInputChannels(), s->plugin->getTotalNumOutputChannels());
        const ScopedLock sl (lock);
        std::swap (st.chain, c);
        if (ch > st.work.getNumChannels()) st.work.setSize (ch, jmax (block, 1), true, false, true);
    }
    // The console's strips, in order (at least one). A new strip is sized here first, before the audio thread sees it;
    // removed ones are freed by the caller after this returns.
    void setStrips (std::vector<Strip*> list)
    {
        for (auto* s : list)
            if (std::find (strips.begin(), strips.end(), s) == strips.end()) // new: not on air yet
                s->work.setSize (2, jmax (block, 64));
        const ScopedLock sl (lock);
        std::swap (strips, list);
    }
    // Prepares a plug-in for the running device, before it goes into the chain (message thread).
    // the main buses stereo and every other (a sidechain, extra outs) off: the strip (or a rebounce) feeds it 2
    // channels; a plug-in that can't take stereo keeps its own main layout
    static void stereoBuses (AudioProcessor& p)
    {
        auto layout = p.getBusesLayout();
        for (auto* b : { &layout.inputBuses, &layout.outputBuses })
            for (int i = 1; i < b->size(); ++i) b->getReference (i) = AudioChannelSet::disabled();
        auto stereo = layout;
        for (auto* b : { &stereo.inputBuses, &stereo.outputBuses })
            if (! b->isEmpty()) b->getReference (0) = AudioChannelSet::stereo();
        if (! p.setBusesLayout (stereo)) p.setBusesLayout (layout);
    }
    void prepareSlot (Slot& s)
    {
        stereoBuses (*s.plugin);
        // (no setRateAndBufferSizeDetails first: JUCE's VST3 prepareToPlay then thinks it already runs at that size and skips)
        s.plugin->prepareToPlay (rate, jmax (block, 64));
    }
    // The output pair that plays the monitor (the strips with monitor on, the backing track and the metronome).
    void setOutput (int o0) { out0 = o0; }
    // The aux device (or none), read each block into auxBuf; its channels are AUX_BASE on (fixed: reopening the interface never moves them).
    void setAux (Aux* a)
    {
        const ScopedLock sl (lock); // sized here: the callback skips a block rather than wait
        aux = a;
        if (a != nullptr) auxBuf.setSize (a->channels, jmax (block, 64));
    }
    static constexpr int AUX_BASE = 64; // after the interface's 64 (all it opens)

    // Monitoring, the master switch: off (exact silence on every output) or on. Unity: no gain stage between the rack
    // and your ears but each strip's fader.
    void setMonitor (bool on) { monTarget = on ? 1.0f : 0.0f; }
    std::atomic<bool> trackSend { true }; // the track bus (backing track, jam song) in the call: its own Send
    void setLatency (int input, int output) { outLatency = output; deviceLatency = input + output; } // the driver's
    int getDeviceLatency() const { return deviceLatency; } // input + output
    int getOutputLatency() const { return outLatency; }
    int trackDelay() const { return trackDelayNow; }
    std::atomic<float> callPeak { 0 }, voicePeak { 0 }, monPeak { 0 }; // the buses' peaks (the monitor's before its clamp) since the last levels

    void prepare (double r, int b)
    {
        const ScopedLock sl (lock);
        rate = r; block = b;
        for (auto* s : strips)
        {
            s->work.setSize (jmax (2, s->work.getNumChannels()), b);
            for (auto* p : s->chain) prepareSlot (*p);
        }
        trackBuf.setSize (2, b);
        callBus.setSize (2, b);
        jamSend.setSize (2, b);
        voiceBus.setSize (2, b);
        auxBuf.setSize (auxBuf.getNumChannels(), b);
        monBus.setSize (2, b);
        clickBuf.setSize (1, b);
        midi.ensureSize (4096); // a plug-in's MIDI out lands here: room made now, not on the audio thread
        trackRing.clear();
        jamRing.clear();
        mon = 0; // a reopened device starts silent: no first block ramping down from the old monitor gain
    }
    void release()
    {
        const ScopedLock sl (lock);
        for (auto* s : strips) for (auto* p : s->chain) p->plugin->releaseResources();
    }

    String inName, outName; // the CoreAudio devices opened (App::open), for macLatency
    void audioDeviceAboutToStart (AudioIODevice* d) override
    {
        // here, not in open: a driver reset (new buffer) changes it
        int li = d->getInputLatencyInSamples(), lo = d->getOutputLatencyInSamples();
#if JUCE_MAC
        if (d->getTypeName() == "CoreAudio")
        {
            const int b = d->getCurrentBufferSizeSamples();
            li = jmax (li, macLatency (inName, true, b, d->getCurrentSampleRate()));
            lo = jmax (lo, macLatency (outName, false, b, d->getCurrentSampleRate()));
        }
#endif
        setLatency (li, lo);
        prepare (d->getCurrentSampleRate(), d->getCurrentBufferSizeSamples());
    }
    void audioDeviceStopped() override { release(); }
    void audioDeviceError (const String& message) override
    {
        MessageManager::callAsync ([message] { emit (object ({ { "event", "error" }, { "message", "device: " + message } })); });
    }

    void audioDeviceIOCallbackWithContext (const float* const* in, int numIn, float* const* outs, int numOut, int n,
                                           const AudioIODeviceCallbackContext&) override
    {
        const ScopedNoDenormals noDenormals; // the driver's thread may not flush them: a decaying tail would spike the CPU
        const ScopedTryLock sl (lock);
        bool fits = sl.isLocked() && n <= trackBuf.getNumSamples() && n <= callBus.getNumSamples() && n <= jamSend.getNumSamples() && n <= voiceBus.getNumSamples()
                 && n <= monBus.getNumSamples() && n <= clickBuf.getNumSamples() && (aux == nullptr || n <= auxBuf.getNumSamples());
        for (auto* s : strips) fits = fits && n <= s->work.getNumSamples();
        if (! fits) // a chain swap, or a block bigger than prepared: never allocate here
        {
            for (int c = 0; c < numOut; ++c) if (outs[c] != nullptr) FloatVectorOperations::clear (outs[c], n);
            return;
        }

        // a plug-in's (or a float track file's) NaN or Inf never reaches the headphones (a float driver takes it raw) or
        // the call: jlimit lets NaN through. ±64, not ±1: the call stays unclipped for the page's soft clip
        const auto finite = [n] (AudioBuffer<float>& b)
        {
            for (int c = 0; c < 2; ++c)
                for (auto* x = b.getWritePointer (c), * e = x + n; x < e; ++x) *x = std::isfinite (*x) ? jlimit (-64.0f, 64.0f, *x) : 0.0f;
        };
        callBus.clear (0, n);
        jamSend.clear (0, n);
        voiceBus.clear (0, n);
        monBus.clear (0, n);
        if (aux != nullptr && aux->device == nullptr) pumpNullAux (*aux, n);
        if (aux != nullptr) aux->read (auxBuf, n, jam.isRecording()); // a take's placement holds: no margin change mid-take, ever
        constexpr int mi = AUX_BASE;
        const auto input = [&] (int i) -> const float* // a main input, or an aux channel after them
        {
            if (i < 0 || i >= JAM_BASE) return nullptr; // a jam track's dry pair: Jam::dry fills it
            if (i < mi) return i < numIn ? in[i] : nullptr;
            return aux != nullptr && i - mi < auxBuf.getNumChannels() ? auxBuf.getReadPointer (i - mi) : nullptr;
        };
        bool solo = false;
        for (auto* s : strips) solo = solo || s->solo;
        int pl = 0; // the most plug-in latency of any strip (sent or not: toggling Send never moves the track)
        for (auto* s : strips)
        {
            // The strip's input: one channel duplicated to stereo, or a stereo pair kept stereo, into its first plug-in.
            // (A view: up to 31 channels it keeps its pointers inline, no allocation; make refuses a plug-in needing more.)
            AudioBuffer<float> buf (s->work.getArrayOfWritePointers(), s->work.getNumChannels(), n);
            buf.clear();
            const auto* l = input (s->in0);
            const auto* r = s->in1 >= 0 && input (s->in1) != nullptr ? input (s->in1) : l;
            if (l != nullptr) buf.copyFrom (0, 0, l, n);
            if (r != nullptr) buf.copyFrom (1, 0, r, n);
            if (s->in0 >= JAM_BASE) jam.dry (s->in0 - JAM_BASE, s->latency(), buf, n); // before jam.play consumes the block
            s->inPeak = jmax (s->inPeak.load(), buf.getMagnitude (0, n)); // the converter's level: the page warns at full scale
            // The mix, read whole: one caught mid-store (seq odd or moved) holds last block's values for this block, so an
            // old fader never goes out with a new send (#530); lock-free, the next block takes the new mix
            const unsigned seq = s->seq;
            const float trim = s->trim, gain = s->mute ? 0.0f : s->gain.load(), pan = s->pan;
            const bool sent = s->send, heard = solo ? s->solo.load() : s->monitor.load();
            const bool held = (seq & 1) != 0 || s->seq != seq;
            const float tt = held ? s->t : trim; // the trim, ramped over the block: a take records after it
            buf.applyGainRamp (0, n, s->t, tt);
            s->t = tt;
            jam.captureDry (*s, buf, n); // the dry take: what goes into the rack

            int lat = 0;
            for (auto* slot : s->chain) // PRE -> amp -> POST
            {
                auto& p = *slot->plugin;
                AudioBuffer<float> view (s->work.getArrayOfWritePointers(), jmax (2, p.getTotalNumInputChannels(), p.getTotalNumOutputChannels()), n);
                if (slot->bypass) p.processBlockBypassed (view, midi); else p.processBlock (view, midi);
                midi.clear();
                if (p.getTotalNumOutputChannels() == 1) buf.copyFrom (1, 0, buf, 0, 0, n); // a mono plug-in: both sides
                lat += p.getLatencySamples();
            }
            finite (buf); // work now holds what a take records: after the rack, before the fader

            // The fader (gain, mute, pan as a balance: centre is unity on both sides), then into the call and the
            // monitor; each bus's whole gain (fader × Send or Listen) ramps to its new value over the block (no clicks).
            // Solo picks what the monitor plays.
            const auto side = held ? std::array<float, 2> { s->l, s->r } : balance (gain, pan);
            const float was[] = { s->l, s->r };
            const float st = held ? s->s : sent ? 1.0f : 0.0f, mt = held ? s->m : heard ? 1.0f : 0.0f;
            float pk = 0, sq = 0;
            for (int c = 0; c < 2; ++c)
            {
                const auto* x = buf.getReadPointer (c);
                // a jam-input strip lines up with the undelayed track: its call share goes through the track's delay (#701)
                auto* cb = (s->in0 >= JAM_BASE ? jamSend : s->bus == 1 ? voiceBus : callBus).getWritePointer (c);
                auto* mb = monBus.getWritePointer (c);
                for (int i = 0; i < n; ++i)
                {
                    const float y = x[i] * ramp (was[c], side[(size_t) c], i, n);
                    pk = jmax (pk, std::abs (y));
                    sq += y * y;
                    // one ramp of the product, not a product of two ramps: fader down + Send on in one mix would peak at
                    // a quarter of the old fader mid-block (#530)
                    cb[i] += x[i] * ramp (was[c] * s->s, side[(size_t) c] * st, i, n);
                    mb[i] += x[i] * ramp (was[c] * s->m, side[(size_t) c] * mt, i, n);
                }
            }
            s->l = side[0]; s->r = side[1]; s->s = st; s->m = mt;
            s->peak = jmax (s->peak.load(), pk);
            s->sumSq = s->sumSq + sq; // the meter reader may reset between these: one block lost from a meter, harmless
            s->count = s->count + 2 * n;
            if (s->in0 < JAM_BASE) pl = jmax (pl, lat); // a jam-input strip's rack is read ahead for: it never moves the track
        }
        jam.capture (n); // the takes: what each armed strip's rack made, all from the same sample

        // The backing track, after the rack, at its own volume: only its FIFO (its reader thread decodes ahead)
        trackBuf.clear (0, n);
        track.read (trackBuf, n);
        clickBuf.clear (0, n);
        jam.play (trackBuf, clickBuf.getWritePointer (0), n); // the jam timeline on the track bus: monitored, and delayed for the call, like the track
        finite (trackBuf);

        // Hearing yourself: the monitored strips and the track (and the metronome, only here: never the call or a take)
        // on the chosen output pair, under the master switch, ramped over one block. Every other output is silent.
        const float m0 = mon, m1 = monTarget;
        float mp = 0, cp = 0; // the monitor's (before its clamp) and the call's peaks (above 1: over full scale)
        const int o0 = out0;
        for (int c = 0; c < numOut; ++c)
        {
            if (outs[c] == nullptr) continue;
            const int side = c - o0;
            if (side != 0 && side != 1) { FloatVectorOperations::clear (outs[c], n); continue; }
            const auto* g = monBus.getReadPointer (side);
            const auto* t = trackBuf.getReadPointer (side);
            const auto* k = clickBuf.getReadPointer (0);
            for (int i = 0; i < n; ++i)
            {
                const float v = (g[i] + t[i] + k[i]) * ramp (m0, m1, i, n);
                mp = jmax (mp, std::abs (v));
                outs[c][i] = jlimit (-1.0f, 1.0f, v);
            }
            if (c < (int) outPeaks.size()) outPeaks[(size_t) c] = jmax (outPeaks[(size_t) c].load(), FloatVectorOperations::findMaximum (outs[c], n), -FloatVectorOperations::findMinimum (outs[c], n));
        }
        mon = m1;
        monPeak = jmax (monPeak.load(), mp);

        // The call: the strips sent + the track (while its own Send is on). You hear the track after the output latency, and what you play to it
        // comes back after the input latency and the plug-ins': the track waits that long here, so both reach friends as
        // you played. shortcut: one delay for the track (the slowest rack), none per strip; PDC per strip if a faster
        // rack audibly leads
        const int d = jlimit (0, MAX_DELAY, deviceLatency.load() + pl);
        trackDelayNow = d;
        auto& buf = callBus;
        const float s0 = ts, s1 = trackSend ? 1.0f : 0.0f; // the track's Send, ramped over the block; its delay line runs either way
        for (int c = 0; c < 2; ++c)
        {
            auto* ring = trackRing.getWritePointer (c);
            auto* jring = jamRing.getWritePointer (c);
            const auto* t = trackBuf.getReadPointer (c);
            const auto* j = jamSend.getReadPointer (c); // already under its strip's own Send
            auto* o = buf.getWritePointer (c);
            for (int i = 0; i < n; ++i)
            {
                ring[(tw + i) & TRACK_MASK] = t[i];
                jring[(tw + i) & TRACK_MASK] = j[i];
                const float v = o[i] + ring[(tw + i - d) & TRACK_MASK] * ramp (s0, s1, i, n) + jring[(tw + i - d) & TRACK_MASK];
                cp = jmax (cp, std::abs (v));
                o[i] = v; // unclamped: the page's soft clip shapes it
            }
        }
        tw = (tw + n) & TRACK_MASK;
        ts = s1;
        callPeak = jmax (callPeak.load(), cp);
        // the voice bus: its strips alone (the track rides the instrument bus), unclamped like the call
        voicePeak = jmax (voicePeak.load(), voiceBus.getMagnitude (0, 0, n), voiceBus.getMagnitude (1, 0, n));
        push (buf, voiceBus, n);
        ++callbacks;
    }

    // Stats since the last call, then reset (callbacks and outPeaks: pf-host.test.js reads them).
    var take()
    {
        Array<var> peaks;
        for (auto& p : outPeaks) peaks.add (p.exchange (0));
        return object ({ { "callbacks", callbacks.exchange (0) }, { "outPeaks", peaks }, { "pcmDropped", pcmDropped.load() } });
    }

    // The null device: an internal clock calling the callback with 4 inputs (2 test tones, then outputs 1-2 back after
    // `back` samples: its real in + out latency, two blocks unless a test made up more) and 4 outputs, `out` of it the
    // output's. Catches up in bursts after each sleep (Windows sleeps in ~1-16 ms steps); the call's 20 ms buffer evens that out.
    void startClock (double r, int b, int back, int outDelay)
    {
        stopClock();
        prepare (r, b);
        clockRunning = true;
        airBlock = outDelay;
        clock = std::thread ([this, r, b, back]
        {
            static constexpr int BACK = 1 << 17; // > the longest back (two 4096 blocks + 2 x 3 x 12000 made up)
            AudioBuffer<float> ins (NULL_CH, b), io (NULL_CH, b), loop (2, BACK);
            loop.clear();
            double phase = 0;
            const auto start = Time::getMillisecondCounterHiRes();
            int64 done = 0;
            airDone = 0;
            while (clockRunning)
            {
                const auto due = (int64) ((Time::getMillisecondCounterHiRes() - start) * r / 1000.0);
                for (int k = 0; done + b <= due && k < 100; ++k, done += b)
                {
                    const auto toAir = [&] { for (int i = 0; i < b; ++i) air[(size_t) ((done + i) & (AIR - 1))] = io.getSample (0, i); airDone = done + b; };
                    for (int c = 0; c < 2; ++c)
                    {
                        for (int i = 0; i < b; ++i) ins.setSample (c, i, 0.05f * (float) std::sin ((phase + i) * MathConstants<double>::twoPi * 110.0 * (c + 1) / r));
                        for (int i = 0; i < b; ++i) ins.setSample (c + 2, i, loop.getSample (c, (int) ((done + i - back) & (BACK - 1)))); // cleared: silence before
                    }
                    phase = std::fmod (phase + b, r); // every tone is a whole number of Hz: periodic over 1 s
                    io.clear();
                    audioDeviceIOCallbackWithContext (ins.getArrayOfReadPointers(), NULL_CH, io.getArrayOfWritePointers(), NULL_CH, b, {});
                    toAir();
                    for (int c = 0; c < 2; ++c) for (int i = 0; i < b; ++i) loop.setSample (c, (int) ((done + i) & (BACK - 1)), io.getSample (c, i));
                }
                if (done + b <= due) done = due; // fell more than 100 blocks behind (a stalled machine): skip ahead
                Thread::sleep (1);
            }
            release();
        });
    }
    void stopClock() { clockRunning = false; if (clock.joinable()) clock.join(); airDone = -1; }

    // The null device's output 1 as a mic in the room hears it at its frame j: what a callback played, its output latency
    // (airBlock) later. On the engine's thread (pumpNullAux): never waits; not played yet, or gone, is silence.
    float heardAt (double j)
    {
        j -= airBlock;
        const auto done = airDone.load();
        if (done < 0 || j < 0 || (int64) j + 1 >= done) return 0;
        const auto k = (int64) j;
        if (k + AIR <= done) return 0;
        const float f = (float) (j - (double) k);
        return air[(size_t) (k & (AIR - 1))] * (1.0f - f) + air[(size_t) ((k + 1) & (AIR - 1))] * f;
    }

    static constexpr int NULL_CH = 4;
    std::atomic<int> pcmDropped { 0 }; // blocks of call PCM dropped since launch: nobody read stdout in time

private:
    // RT side of the feed: both buses' stereo, interleaved as 4 channels, into a lock-free FIFO; the feed thread writes
    // it to stdout as float32.
    void push (const AudioBuffer<float>& a, const AudioBuffer<float>& b, int n)
    {
        int s1, n1, s2, n2;
        if (fifo.getFreeSpace() < n) { ++pcmDropped; return; } // Electron isn't reading: drop, never block
        fifo.prepareToWrite (n, s1, n1, s2, n2);
        const auto put = [&] (int at, int from, int count)
        {
            for (int i = 0; i < count; ++i)
            {
                auto* f = &ring[(size_t) (4 * (at + i))];
                f[0] = a.getSample (0, from + i); f[1] = a.getSample (1, from + i); f[2] = b.getSample (0, from + i); f[3] = b.getSample (1, from + i);
            }
        };
        put (s1, 0, n1);
        put (s2, n1, n2);
        fifo.finishedWrite (n1 + n2);
    }

    void run() override
    {
        std::vector<float> pcm (4 * CHUNK);
        while (! threadShouldExit())
        {
            if (fifo.getNumReady() < CHUNK) { wait (1); continue; }
            int s1, n1, s2, n2;
            fifo.prepareToRead (CHUNK, s1, n1, s2, n2);
            std::copy_n (ring.begin() + 4 * s1, 4 * n1, pcm.begin());
            std::copy_n (ring.begin() + 4 * s2, 4 * n2, pcm.begin() + 4 * n1);
            fifo.finishedRead (n1 + n2);
            if (std::fwrite (pcm.data(), sizeof (float), pcm.size(), out) != pcm.size() || std::fflush (out) != 0)
            {
                MessageManager::callAsync ([] { JUCEApplication::quit(); }); // Electron is gone
                return;
            }
        }
    }

    static constexpr int CHUNK = 480; // 10 ms at 48 kHz, as loopback-capture sends for Add app
    static constexpr int RING = 48000; // 1 s of 4-channel frames
    FILE* out;
    AbstractFifo fifo { RING };
    std::vector<float> ring = std::vector<float> (4 * RING);
    Aux* aux = nullptr; // swapped under the lock
    // The null aux device: its own clock 0.05% fast (the drift correction at work, inside its 0.1% reach so an excess fill
    // drains), counted on the engine's frames; input latency one block; its second input hears the null device's out 1
    // (a mic in the room; silence beside a real interface). Its blocks are written here, just before the engine reads it.
    void pumpNullAux (Aux& a, int n)
    {
        const int b = a.block;
        const double r = a.rate * 1.0005, at = (double) (airDone.load() - a.simEngine); // the null device's frame at its open
        a.simEngine += n;
        for (; a.simDone + b <= (int64) ((double) a.simEngine * r / 48000.0); a.simDone += b)
        {
            for (int i = 0; i < b; ++i)
            {
                const double t = (double) (a.simDone + i) / r;
                a.simIns.setSample (0, i, 0.05f * (float) std::sin (MathConstants<double>::twoPi * a.tone * t));
                a.simIns.setSample (1, i, 0.05f * (float) std::sin (MathConstants<double>::twoPi * 440.0 * t) + heardAt (at + (t - b / r) * 48000.0));
            }
            a.write (a.simIns.getArrayOfReadPointers(), 2, b);
        }
    }

    AudioBuffer<float> auxBuf { 2, 64 };
    // what the null device's output 1 played, for the null aux device's mic (heard): by main sample index
    static constexpr int AIR = 1 << 15;
    std::vector<float> air = std::vector<float> (AIR);
    std::atomic<int64> airDone { -1 };
    std::atomic<int> airBlock { 64 };

    CriticalSection lock;
    std::vector<Strip*> strips; // swapped under the lock
    std::atomic<int> out0 { 0 };
    std::atomic<bool> clockRunning { false };
    std::atomic<float> monTarget { 0 };
    float mon = 0, ts = 1; // the monitor's gain and the track's send in the last block
    // the track's delay line for the call: up to 200 ms
    static constexpr int MAX_DELAY = 9600, TRACK_MASK = 16383;
    AudioBuffer<float> trackRing { 2, TRACK_MASK + 1 }, jamRing { 2, TRACK_MASK + 1 }; // jamRing: the jam-input strips' call share
    int tw = 0;
    std::atomic<int> deviceLatency { 0 }, outLatency { 0 }, trackDelayNow { 0 };
    std::thread clock;
    AudioBuffer<float> trackBuf { 2, 64 }, callBus { 2, 64 }, jamSend { 2, 64 }, voiceBus { 2, 64 }, monBus { 2, 64 }, clickBuf { 1, 64 };
    MidiBuffer midi;
    double rate = 48000;
    int block = 0;
    std::atomic<int> callbacks { 0 };
    std::array<std::atomic<float>, 16> outPeaks {};

public:
    Jam jam { lock }; // after the lock they use
    Track track { lock };
};

class EditorWindow final : public DocumentWindow
{
public:
    EditorWindow (const String& name, AudioProcessorEditor* e, std::function<void()> onClose)
        : DocumentWindow (name + " - Ping Floyd", Colours::black, DocumentWindow::closeButton | DocumentWindow::minimiseButton),
          closed (std::move (onClose))
    {
        setUsingNativeTitleBar (true);
        setAlwaysOnTop (true); // above the app, which is where the player is looking
        setContentOwned (e, true);
        setResizable (e->isResizable(), false);
        centreWithSize (getWidth(), getHeight());
    }
    void closeButtonPressed() override { setVisible (false); closed(); }
    ~EditorWindow() override { if (isVisible()) closed(); } // dropped while shown (its strip removed, the amp reloaded): main stops counting it

private:
    std::function<void()> closed;
};

// ---------- render: a MIDI region to an audio file (a bounce), offline on its own thread, with no device open
// Its own instance of the instrument (PfSynth or a VST3) at 48 kHz in 512-sample blocks, non-realtime (as fast as the
// plug-in goes; `rt` paces it to real time for plug-ins that render wrong offline). The file is `pre` samples of lead-in
// (warm-up: a note at region sample k is at file sample pre + k), the region, then its tail: until the output stays under
// -90 dBFS for 200 ms, at most `tailMax`, cut after the last sound. The plug-in's latency is compensated: its first
// getLatencySamples() output samples are dropped. A .flac is written as a WAV first and converted, as a take is.
// A rebounce (#514) instead plays `src` (a 48 kHz file, from its sample srcIn: region sample k is file sample srcIn + k,
// the lead-in its samples before) through `chain` (a rack: PRE, the amp, POST), the chain's whole latency compensated.
struct Render final : private Thread
{
    String id;
    File file;
    std::vector<int64> notes; // [on, length, key, velocity] in samples from the region's start
    int64 length = 0, pre = 0, tailMax = 0, srcIn = 0;
    bool rt = false;
    std::unique_ptr<AudioProcessor> proc; // made, prepared and freed on the message thread
    std::vector<std::unique_ptr<AudioProcessor>> chain; // a rebounce's rack (proc null), the same
    std::unique_ptr<AudioFormatReader> src;
    std::function<void (Render*)> done;   // the thread finished (posted to the message thread), with
    var result;                           // its last event (render.done or render.error), sent once it's gone

    Render() : Thread ("pf-render") {}
    ~Render() override { stopThread (60000); }
    void begin() { startThread (Thread::Priority::normal); }
    void stop() { signalThreadShouldExit(); }
    static constexpr int BLOCK = 512;

private:
    static constexpr int64 QUIET = 9600; // 200 ms
    void finish (const var& v) { result = v; MessageManager::callAsync ([d = done, self = this] { d (self); }); }

    void run() override
    {
        struct Ev { int64 at; int key; float vel; };
        std::vector<Ev> ev; // vel 0: a note-off; at a tie, offs first (a re-struck key)
        for (size_t i = 0; i + 3 < notes.size(); i += 4)
            if (notes[i] < length)
            {
                ev.push_back ({ pre + notes[i], (int) notes[i + 2], (float) notes[i + 3] / 127.0f });
                ev.push_back ({ pre + jmin (length, notes[i] + notes[i + 1]), (int) notes[i + 2], 0.0f }); // cut at the region's end
            }
        ScopedNoDenormals noDenormals;
        std::stable_sort (ev.begin(), ev.end(), [] (const Ev& a, const Ev& b) { return a.at < b.at || (a.at == b.at && a.vel == 0 && b.vel > 0); });

        const auto rec = Jam::recPath (file);
        auto w = Jam::fileWriter (rec, 2);
        if (w == nullptr) return finish (object ({ { "event", "render.error" }, { "render", id }, { "error", "can't write " + file.getFileName() } }));
        int latency = proc ? jmax (0, proc->getLatencySamples()) : 0, width = proc ? jmax (2, proc->getTotalNumInputChannels(), proc->getTotalNumOutputChannels()) : 2;
        const int outs = proc ? proc->getTotalNumOutputChannels() : 2; // a chain's mono plug-in is spread to both sides below
        for (auto& p : chain) { latency += jmax (0, p->getLatencySamples()); width = jmax (width, p->getTotalNumInputChannels(), p->getTotalNumOutputChannels()); }
        AudioBuffer<float> buf (width, BLOCK), body (2, BLOCK), in (2, BLOCK);
        std::vector<float> tail[2]; // held until we know where the sound ends
        MidiBuffer midi;
        const int64 bodyEnd = pre + length;
        int64 t = 0, lastLoud = -1;
        float peak = 0;
        size_t e = 0;
        int told = 0;
        const double t0 = Time::getMillisecondCounterHiRes();
        bool more = true;
        while (more && ! threadShouldExit())
        {
            midi.clear();
            for (; e < ev.size() && ev[(size_t) e].at < t + BLOCK; ++e)
                midi.addEvent (ev[e].vel > 0 ? MidiMessage::noteOn (1, ev[e].key, ev[e].vel) : MidiMessage::noteOff (1, ev[e].key), (int) (ev[e].at - t));
            buf.clear();
            if (proc) proc->processBlock (buf, midi);
            else
            {
                // the source's samples for region samples t - pre ... (none before the file or past the region)
                const int64 at = t - pre, a = jmax<int64> (at, -srcIn), b = jmin<int64> (at + BLOCK, length);
                if (b > a)
                {
                    src->read (&in, 0, (int) (b - a), srcIn + a, true, true);
                    for (int c = 0; c < 2; ++c) buf.copyFrom (c, (int) (a - at), in, src->numChannels > 1 ? c : 0, 0, (int) (b - a));
                }
                for (auto& p : chain)
                {
                    AudioBuffer<float> view (buf.getArrayOfWritePointers(), jmax (2, p->getTotalNumInputChannels(), p->getTotalNumOutputChannels()), BLOCK);
                    p->processBlock (view, midi);
                    midi.clear();
                    if (p->getTotalNumOutputChannels() == 1) buf.copyFrom (1, 0, buf, 0, 0, BLOCK);
                }
            }
            int n = 0;
            for (int i = 0; i < BLOCK && more; ++i)
            {
                const int64 o = t + i - latency; // the output sample this is
                if (o < 0) continue;
                const float l = buf.getSample (0, i), r = outs > 1 ? buf.getSample (1, i) : l;
                const float a = jmax (std::abs (l), std::abs (r));
                peak = jmax (peak, a);
                if (a > 3.1623e-5f) lastLoud = o; // -90 dBFS
                if (o < bodyEnd) { body.setSample (0, n, l); body.setSample (1, n, r); ++n; }
                else if (o - bodyEnd >= tailMax || o - jmax (lastLoud, bodyEnd - 1) > QUIET) more = false;
                else { tail[0].push_back (l); tail[1].push_back (r); }
            }
            if (n > 0) w->writeFromAudioSampleBuffer (body, 0, n);
            t += BLOCK;
            if (const int pct = (int) jmin<int64> (9, (t - latency) * 10 / jmax<int64> (1, bodyEnd)); pct > told)
            {
                told = pct;
                emit (object ({ { "event", "render" }, { "render", id }, { "pct", pct * 10 } }));
            }
            if (rt) if (const double wait = t0 + t / 48.0 - Time::getMillisecondCounterHiRes(); wait > 1) Thread::sleep ((int) wait);
        }
        const int64 tl = jlimit<int64> (0, (int64) tail[0].size(), lastLoud + 1 - bodyEnd); // cut after the last sound
        if (! threadShouldExit() && tl > 0)
        {
            const float* chans[2] = { tail[0].data(), tail[1].data() };
            w->writeFromFloatArrays (chans, 2, (int) tl);
        }
        w = nullptr; // closes the file
        if (threadShouldExit()) // render.stop, a take starting, or a quit
        {
            rec.deleteFile();
            return finish (object ({ { "event", "render.error" }, { "render", id }, { "error", "stopped" } }));
        }
        const auto out = Jam::finish (file); // the FLAC, or the WAV if converting failed
        finish (object ({ { "event", "render.done" }, { "render", id }, { "file", out.getFullPathName() }, { "end", bodyEnd + tl },
                          { "pre", pre }, { "tail", tl }, { "peak", peak }, { "latencySamples", latency } }));
    }
};

class App final : public JUCEApplication, private Timer, private ChangeListener
{
public:
    const String getApplicationName() override { return "pf-host"; }
    const String getApplicationVersion() override { return {}; } // required by JUCEApplication; nothing reads it
    bool moreThanOneInstanceAllowed() override { return true; }

    void initialise (const String&) override
    {
        replies = repliesFile(); // first: privateStdout's dup would take a free fd 3
        auto* out = privateStdout();
#if JUCE_WINDOWS
        pfNoPowerThrottling(); // its 1 ms timer and full speed while no window shows (pf-win.cpp)
#endif
#if JUCE_MAC
        Process::setDockIconVisible (false); // an accessory: no Dock icon or menu bar, but its editor windows can take the keyboard
#endif
        addDefaultFormatsToManager (formats);
        if (const auto args = getCommandLineParameterArray(); args.contains ("--scan"))
        {
            scan (out, args);
            return quit();
        }
        engine = std::make_unique<Engine> (out);
        strips.push_back (std::make_unique<Strip>()); // until a strips command: one strip, as before strips existed
        strips[0]->id = "main";
        engine->setStrips ({ strips[0].get() });
        trackFormats.registerBasicFormats();
        devices.addChangeListener (this);
        const auto plugin = findPlugin();
        emit (object ({ { "event", "ready" }, { "pcm", 4 }, // stdout: 4 float32 channels (native-host checks)
                        { "plugin", plugin.exists() ? var (plugin.getFullPathName()) : var() } }));

        std::thread ([]
        {
            std::string line;
            while (std::getline (std::cin, line))
                MessageManager::callAsync ([s = String::fromUTF8 (line.c_str())] { if (auto* a = static_cast<App*> (JUCEApplication::getInstance())) a->handle (s); });
            MessageManager::callAsync ([] { JUCEApplication::quit(); }); // Electron closed our stdin (or died)
        }).detach();
    }

    void shutdown() override
    {
        if (! engine) return; // --scan
        stopTimer();
        render = nullptr; // stops it (its file deleted) before the plug-ins go
        closeAux(); // the null aux is pumped from the engine's own callback
        closeDevice();
        engine->jam.disarm(); // armed, never recorded: no header-only file for the next launch to offer as a take
        editors.clear();
        engine->setStrips ({});
        engine = nullptr; // stops the feed thread
        strips.clear(); // the plug-ins, after the engine stopped using them
    }

    void handle (const String& line)
    {
        const auto msg = JSON::parse (line);
        const auto id = msg["id"];
        auto reply = [&] (var v) { v.getDynamicObject()->setProperty ("id", id); v.getDynamicObject()->setProperty ("ok", true); emit (v); };
        auto refuse = [&] (const String& why) { emit (object ({ { "id", id }, { "ok", false }, { "error", why } })); };
        const auto cmd = msg["cmd"].toString();

        if (cmd == "list") return reply (object ({ { "types", list() } }));
        if (cmd == "open") { const auto err = open (msg); return err.isEmpty() ? reply (deviceInfo()) : refuse (err); }
        if (cmd == "route") { const auto err = route (msg); return err.isEmpty() ? reply (object ({})) : refuse (err); }
        if (cmd == "strips") { const auto err = setStrips (msg); return err.isEmpty() ? reply (stripList()) : refuse (err); }
        if (cmd == "mix" && msg["strip"].isString() && msg["strip"].toString() == TRACK) // the track bus: only its Send
        {
            for (auto* k : { "gain", "pan", "mute", "solo", "monitor" }) if (msg.hasProperty (k)) return refuse ("the track bus takes only send");
            if (msg.hasProperty ("send") && ! msg["send"].isBool()) return refuse ("send must be true or false");
            if (msg.hasProperty ("send")) engine->trackSend = (bool) msg["send"];
            return reply (object ({ { "strip", TRACK }, { "send", engine->trackSend.load() } }));
        }
        if (cmd == "mix") { const auto err = mix (msg); return err.isEmpty() ? reply (mixInfo (*stripOf (msg))) : refuse (err); }
        if (cmd == "close") { closeAux(); closeDevice(); return reply (object ({})); }
        if (cmd == "aux") { const auto err = openAux (msg); return err.isEmpty() ? reply (deviceInfo()) : refuse (err); }
        if (cmd == "auxNudge") // pf-host.test.js only: a step in the aux FIFO's fill (a stall, a lost buffer), for the steer's anti-windup
        {
            if (! getCommandLineParameterArray().contains ("--test")) return refuse ("auxNudge is for tests only");
            if (! aux || ! msg["frames"].isInt()) return refuse ("auxNudge needs an open aux and whole frames");
            aux->nudge = jlimit (-48000, 48000, (int) msg["frames"]);
            return reply (object ({}));
        }
        if (cmd == "mixStall") // pf-host.test.js only: the next mix or jam.mix sleeps between storing its gain and the rest (#530)
        {
            if (! getCommandLineParameterArray().contains ("--test")) return refuse ("mixStall is for tests only");
            if (! num (msg["ms"], 0, 10000, true)) return refuse ("mixStall needs ms: 0-10000");
            mixStall = (int) msg["ms"];
            return reply (object ({}));
        }
        if (cmd == "trackStall") // pf-host.test.js only: the backing track's reader sleeps in its next read (a disk that stops answering)
        {
            if (! getCommandLineParameterArray().contains ("--test")) return refuse ("trackStall is for tests only");
            if (! num (msg["ms"], 0, 10000, true)) return refuse ("trackStall needs ms: 0-10000");
            engine->track.stall = (int) msg["ms"];
            return reply (object ({}));
        }
        if (cmd == "meters") { meters = (bool) msg["on"]; if (meters) levels(); return reply (object ({})); } // on: the peaks since now, not since off
        if (cmd == "monitor")
        {
            engine->setMonitor ((bool) msg["on"]);
            // `guitar` (default true until a strips command) is the first strip's monitor: the one-strip protocol's "track only"
            if (msg.hasProperty ("guitar") || ! stripsSent) strips[0]->monitor = ! msg.hasProperty ("guitar") || (bool) msg["guitar"];
            return reply (object ({}));
        }
        // the rack commands: of {strip} (an id), else the first strip
        static const StringArray rackCmds { "load", "amp", "add", "remove", "move", "bypass", "rack", "editor", "getState", "setState" };
        auto* st = stripOf (msg);
        if (st == nullptr && rackCmds.contains (cmd)) return refuse ("no such strip");
        if (cmd == "load")
        {
            // any file as a plug-in: only for pf-host.test.js (main never sends a path)
            if (msg.hasProperty ("path") && ! getCommandLineParameterArray().contains ("--test")) return refuse ("path is for tests only");
            const auto f = msg["path"].isString() ? File (msg["path"].toString()) : findPlugin();
            if (! f.exists()) return emit (object ({ { "id", id }, { "ok", false }, { "missing", true }, { "error", "TONE3000 plug-in not installed" } }));
            String err;
            auto s = make (f.getFullPathName(), {}, err);
            if (s == nullptr) return refuse (err);
            s->id = 0;
            editors.erase (st->amp.get()); // belongs to the old plug-in
            std::swap (st->amp, s);
            rebuild (*st);
            s = nullptr; // the old one, after the swap
            return reply (slotInfo (*st->amp));
        }
        if (cmd == "amp")
        {
            // an amp off the chain missed every device reopen: prepare it for the current buffer before it plays again
            if (st->amp && ! st->ampOn && (bool) msg["on"]) engine->prepareSlot (*st->amp);
            st->ampOn = (bool) msg["on"];
            rebuild (*st);
            return reply (object ({ { "latencySamples", st->latency() } }));
        }
        if (cmd == "add")
        {
            auto* side = msg["side"] == var ("pre") ? &st->pre : msg["side"] == var ("post") ? &st->post : nullptr;
            if (side == nullptr) return refuse ("side must be pre or post");
            if (side->size() >= 6) return refuse ("6 effects per side at most");
            String err;
            auto s = make (msg["file"].toString(), msg["uid"].toString(), err);
            if (s == nullptr) return refuse (err);
            if (msg.hasProperty ("latency")) // pf-host.test.js: a built-in Delay set to that many samples, reporting them
            {
                if (! getCommandLineParameterArray().contains ("--test")) return refuse ("latency is for tests only");
                if (! num (msg["latency"], 0, 48000, true)) return refuse ("latency must be 0-48000 samples");
                s->plugin->setLatencySamples ((int) msg["latency"]);
            }
            s->id = ++lastId;
            auto& info = *s;
            side->insert (side->begin() + jlimit (0, (int) side->size(), (int) msg["index"]), std::move (s));
            rebuild (*st);
            return reply (slotInfo (info));
        }
        if (cmd == "remove" || cmd == "move" || cmd == "bypass")
        {
            Slots* list;
            auto it = find (*st, (int) msg["slot"], list);
            if (it == list->end()) return refuse ("no such effect");
            if (cmd == "bypass") { (*it)->bypass = (bool) msg["on"]; return reply (object ({})); }
            const auto at = it - list->begin();
            auto s = std::move (*it);
            list->erase (it);
            if (cmd == "move")
            {
                auto* to = msg["side"] == var ("post") ? &st->post : &st->pre;
                if (to->size() >= 6) { list->insert (list->begin() + at, std::move (s)); return refuse ("6 effects per side at most"); }
                to->insert (to->begin() + jlimit (0, (int) to->size(), (int) msg["index"]), std::move (s));
                rebuild (*st);
                return reply (rack (*st));
            }
            editors.erase (s.get());
            rebuild (*st);
            s->plugin->releaseResources(); // off the audio thread, after it stopped using it
            s = nullptr;
            return reply (rack (*st));
        }
        if (cmd == "rack") return reply (rack (*st));
        if (cmd == "editor" && ! msg["show"] && msg["slot"].isVoid()) { for (auto& [k, w] : editors) w->setVisible (false); return reply (object ({})); } // all
        if (cmd == "editor") { const auto err = showEditor (*st, (int) msg["slot"], (bool) msg["show"]); return err.isEmpty() ? reply (object ({})) : refuse (err); }
        if (cmd == "getState" || cmd == "setState")
        {
            auto* s = slot (*st, (int) msg["slot"]);
            if (s == nullptr) return refuse (msg["slot"].isVoid() || (int) msg["slot"] == 0 ? "no plug-in loaded" : "no such effect");
            auto* p = s->plugin.get();
            if (cmd == "setState")
            {
                MemoryOutputStream mo;
                if (! Base64::convertFromBase64 (mo, msg["state"].toString())) return refuse ("state is not base64");
                p->setStateInformation (mo.getData(), (int) mo.getDataSize());
                return reply (object ({ { "latencySamples", p->getLatencySamples() } }));
            }
            MemoryBlock mb;
            p->getStateInformation (mb);
            return reply (object ({ { "state", Base64::toBase64 (mb.getData(), mb.getSize()) } }));
        }
        if (cmd == "render") { const auto err = startRender (msg); return err.isEmpty() ? reply (object ({ { "render", msg["render"] } })) : refuse (err); }
        if (cmd == "render.stop")
        {
            if (render == nullptr || msg["render"].toString() != render->id) return refuse ("no such render");
            render->stop(); // it answers render.error "stopped"
            return reply (object ({}));
        }
        if (cmd == "track") { const auto err = track (msg); return err.isEmpty() ? reply (trackInfo()) : refuse (err); }
        if (cmd.startsWith ("jam.")) { const auto err = jam (cmd.substring (4), msg); return err.isEmpty() ? reply (engine->jam.info()) : refuse (err); }
        if (cmd == "stats") return reply (stats());
        refuse ("unknown command: " + cmd);
    }

private:
    using Slots = std::vector<std::unique_ptr<Slot>>;

    // ---------- the rack
    // A plug-in from a file (and, for effects, the scanned uid main.js checked), or a built-in effect by its uid
    // ("builtin:<name>", pf-fx.h; no file), prepared for the running device.
    std::unique_ptr<Slot> make (const String& file, const String& uid, String& err)
    {
        if (uid.startsWith ("builtin:"))
        {
            auto p = pfFx (uid);
            if (! p) { err = "no built-in effect " + uid; return nullptr; }
            auto s = std::make_unique<Slot>();
            s->uid = uid;
            s->name = p->getName();
            s->plugin = std::move (p);
            engine->prepareSlot (*s);
            return s;
        }
        OwnedArray<PluginDescription> found;
        auto* d = typeIn (found, file, uid, false);
        if (d == nullptr) { err = "no plug-in in " + file; return nullptr; }
        auto p = formats.createPluginInstance (*d, 48000.0, 64, err);
        if (! p) { err = "the plug-in failed to load: " + err; return nullptr; }
        auto s = std::make_unique<Slot>();
        s->uid = d->createIdentifierString();
        s->name = d->name;
        s->plugin = std::move (p);
        engine->prepareSlot (*s);
        if (jmax (s->plugin->getTotalNumInputChannels(), s->plugin->getTotalNumOutputChannels()) > 31) { err = d->name + " needs more than 31 channels"; return nullptr; } // the callback's views stay allocation-free
        return s;
    }

    // The plug-in type in a file (by the scanned uid, if given; an instrument only if asked), or null
    PluginDescription* typeIn (OwnedArray<PluginDescription>& found, const String& file, const String& uid, bool instrument)
    {
        for (auto* fmt : formats.getFormats()) if (fmt->fileMightContainThisPluginType (file)) fmt->findAllTypesForFile (found, file);
        for (auto* f : found) if ((uid.isEmpty() || f->createIdentifierString() == uid) && (! instrument || f->isInstrument)) return f;
        return nullptr;
    }

    // The chain the audio thread runs: PRE, the amp (if on and loaded), POST.
    void rebuild (Strip& st)
    {
        std::vector<Slot*> c;
        for (auto& s : st.pre) c.push_back (s.get());
        if (st.amp && st.ampOn) c.push_back (st.amp.get());
        for (auto& s : st.post) c.push_back (s.get());
        engine->setChain (st, std::move (c));
    }

    Slots::iterator find (Strip& st, int id, Slots*& list)
    {
        for (auto* l : { &st.pre, &st.post })
            for (auto it = l->begin(); it != l->end(); ++it)
                if ((*it)->id == id) { list = l; return it; }
        list = &st.pre;
        return st.pre.end();
    }
    Slot* slot (Strip& st, int id)
    {
        if (id == 0) return st.amp.get();
        Slots* l;
        auto it = find (st, id, l);
        return it == l->end() ? nullptr : it->get();
    }

    var slotInfo (Slot& s)
    {
        return object ({ { "slot", s.id }, { "uid", s.uid }, { "name", s.name }, { "latencySamples", s.plugin->getLatencySamples() },
                         { "bypass", s.bypass.load() }, { "hasEditor", s.plugin->hasEditor() },
                         { "channels", jmax (s.plugin->getTotalNumInputChannels(), s.plugin->getTotalNumOutputChannels()) }, // what the strip feeds it: 2 (or 1)
                         { "inputBuses", s.plugin->getBusCount (true) } }); // more than 1: a sidechain (off)
    }
    var rack (Strip& st)
    {
        Array<var> a, b;
        for (auto& s : st.pre) a.add (slotInfo (*s));
        for (auto& s : st.post) b.add (slotInfo (*s));
        return object ({ { "strip", st.id }, { "pre", a }, { "post", b }, { "amp", st.amp ? slotInfo (*st.amp) : var() }, { "ampOn", st.ampOn },
                         { "latencySamples", st.latency() } });
    }

    String showEditor (Strip& st, int id, bool show)
    {
        auto* s = slot (st, id);
        auto it = editors.find (s);
        if (! show) { if (s != nullptr && it != editors.end()) it->second->setVisible (false); return {}; }
        if (s == nullptr) return id == 0 ? "no plug-in loaded" : "no such effect";
        if (it == editors.end())
        {
            if (! s->plugin->hasEditor()) return "this plug-in has no window";
            auto* e = s->plugin->createEditorAndMakeActive();
            if (e == nullptr) return "the plug-in's window failed to open";
            it = editors.emplace (s, std::make_unique<EditorWindow> (s->name, e, [id, strip = st.id] { emit (object ({ { "event", "editor" }, { "strip", strip }, { "slot", id }, { "visible", false } })); })).first;
        }
        it->second->setVisible (true);
#if JUCE_MAC
        Process::makeForegroundProcess(); // the click was in Ping Floyd: bring the window in front of it
#endif
        it->second->toFront (true);
        return {};
    }

    // ---------- the console: up to 16 strips, each with its rack and fader
    static constexpr const char* TRACK = "track"; // mix's name for the track bus (the backing track and the jam song)
    Strip* stripOf (const var& msg)
    {
        if (msg["strip"].isVoid()) return strips[0].get();
        for (auto& s : strips) if (s->id == msg["strip"].toString()) return s.get();
        return nullptr;
    }
    // {list: [{id, inputs: [i] | [i, j]}]}: the new strip list, in order. A strip whose id survives keeps its rack and
    // mix; a removed strip's plug-ins are released after the audio thread lets go of them.
    String setStrips (const var& msg)
    {
        const auto* list = msg["list"].getArray();
        if (list == nullptr || list->isEmpty() || list->size() > Jam::MAX_TRACKS) return "list must hold 1-16 strips";
        StringArray ids;
        std::vector<std::pair<int, int>> ins;
        std::vector<int> buses;
        for (auto& v : *list)
        {
            const auto& sid = v["id"];
            if (! v.isObject() || ! sid.isString() || sid.toString().isEmpty() || sid.toString().length() > 32) return "each strip needs an id (1-32 characters)";
            if (sid.toString() == TRACK) return "\"track\" is the track bus";
            if (ids.contains (sid.toString())) return "strip ids must differ";
            ids.add (sid.toString());
            int i0, i1;
            if (const auto err = inputs (v["inputs"], i0, i1); err.isNotEmpty()) return err;
            if (i0 >= JAM_BASE) for (auto& x : ins) if (x.first == i0) return "a jam track's dry pair feeds one strip"; // its EQ keeps one state (TrackEq)
            ins.push_back ({ i0, i1 });
            const auto& b = v["bus"];
            if (! b.isVoid() && (! (b.isInt() || b.isInt64()) || ((int) b != 0 && (int) b != 1))) return "bus must be 0 or 1";
            if (i0 >= JAM_BASE && ! b.isVoid() && (int) b == 1) return "a jam track's dry pair is on bus 0, through the track delay (#701)";
            buses.push_back (b.isVoid() ? 0 : (int) b);
        }
        for (auto& s : strips)
            if (! ids.contains (s->id) && engine->jam.armed (s.get())) return "strip " + s->id + " has a take armed";
        std::vector<std::unique_ptr<Strip>> next;
        for (int k = 0; k < ids.size(); ++k)
        {
            auto it = std::find_if (strips.begin(), strips.end(), [&] (auto& s) { return s && s->id == ids[k]; });
            const bool fresh = it == strips.end();
            auto st = fresh ? std::make_unique<Strip>() : std::move (*it);
            if (fresh) { st->send = false; st->s = 0; } // a new strip stays out of the call (not even a ramp) until its mix sends it
            st->id = ids[k];
            st->in0 = ins[(size_t) k].first; st->in1 = ins[(size_t) k].second; st->bus = buses[(size_t) k];
            next.push_back (std::move (st));
        }
        std::vector<Strip*> live;
        for (auto& s : next) live.push_back (s.get());
        engine->setStrips (std::move (live));
        std::swap (strips, next);
        for (auto& gone : next) // what's left of the old list: removed strips, off the air now
            if (gone)
            {
                std::vector<Slot*> all { gone->amp.get() };
                for (auto* l : { &gone->pre, &gone->post }) for (auto& s : *l) all.push_back (s.get());
                for (auto* s : all) if (s != nullptr) { editors.erase (s); s->plugin->releaseResources(); }
            }
        stripsSent = true;
        return {};
    }
    // [i] (one channel, duplicated to stereo) or [i, j] (a stereo pair)
    static String inputs (const var& v, int& i0, int& i1)
    {
        const auto* a = v.getArray();
        const auto ok = [] (const var& x) { return (x.isInt() || x.isInt64()) && (int) x >= 0 && (int) x <= 95; }; // 64 of the interface + 32 of the aux device
        const auto jam = [] (const var& x) { return (x.isInt() || x.isInt64()) && (int) x >= JAM_BASE && (int) x < JAM_BASE + Jam::MAX_TRACKS; }; // a jam track's dry pair, alone
        if (a != nullptr && a->size() == 1 && jam ((*a)[0])) { i0 = (*a)[0]; i1 = -1; return {}; }
        if (a == nullptr || a->isEmpty() || a->size() > 2 || ! ok ((*a)[0]) || (a->size() == 2 && ! ok ((*a)[1]))) return "inputs must be 1 or 2 channels (0-95), or one jam track's dry pair (128-143)";
        i0 = (*a)[0]; i1 = a->size() == 2 ? (int) (*a)[1] : -1;
        return {};
    }
    var stripList()
    {
        Array<var> a;
        for (auto& s : strips)
        {
            Array<var> ins { s->in0.load() };
            if (s->in1 >= 0) ins.add (s->in1.load());
            a.add (object ({ { "id", s->id }, { "inputs", ins }, { "bus", s->bus.load() } }));
        }
        return object ({ { "strips", a } });
    }
    // {strip?, gain?: dB (up to +18; -100 or less: silence), pan?: -1..1, mute?, solo?, send?, monitor?, trim?: -24..24 dB}: all checked first
    String mix (const var& msg)
    {
        auto* st = stripOf (msg);
        if (st == nullptr) return "no such strip";
        if (msg.hasProperty ("gain") && ! num (msg["gain"], std::numeric_limits<double>::lowest(), 18)) return "gain must be a number of dB, at most 18";
        if (msg.hasProperty ("pan") && ! num (msg["pan"], -1, 1)) return "pan must be -1 to 1";
        if (msg.hasProperty ("trim") && ! num (msg["trim"], -24, 24)) return "trim must be -24 to 24 dB";
        for (auto* k : { "mute", "solo", "send", "monitor" })
            if (msg.hasProperty (k) && ! msg[k].isBool()) return String (k) + " must be true or false";
        ++st->seq; // odd: the audio thread holds last block's mix until every value below is stored
        if (msg.hasProperty ("gain")) { st->db = jmax (-100.0f, (float) msg["gain"]); st->gain = Decibels::decibelsToGain (st->db, -100.0f); }
        if (mixStall > 0) Thread::sleep (std::exchange (mixStall, 0)); // tests: a message thread descheduled mid-mix (#530)
        if (msg.hasProperty ("pan")) st->pan = (float) msg["pan"];
        if (msg.hasProperty ("trim")) { st->trimDb = (float) msg["trim"]; st->trim = Decibels::decibelsToGain (st->trimDb); }
        if (msg.hasProperty ("mute")) st->mute = (bool) msg["mute"];
        if (msg.hasProperty ("solo")) st->solo = (bool) msg["solo"];
        if (msg.hasProperty ("send")) st->send = (bool) msg["send"];
        if (msg.hasProperty ("monitor")) st->monitor = (bool) msg["monitor"];
        ++st->seq;
        return {};
    }
    var mixInfo (Strip& s)
    {
        return object ({ { "strip", s.id }, { "gain", s.db }, { "pan", s.pan.load() }, { "mute", s.mute.load() }, { "solo", s.solo.load() },
                         { "send", s.send.load() }, { "monitor", s.monitor.load() }, { "trim", s.trimDb } });
    }
    // Each strip's post-fader peak and RMS since the last call, in dBFS (-100: silence)
    var levels()
    {
        auto* o = new DynamicObject();
        const auto db = [] (float x) { return std::round (Decibels::gainToDecibels ((double) x, -100.0) * 10.0) / 10.0; }; // 0.1 dB: short lines
        for (auto& s : strips)
        {
            const float pk = s->peak.exchange (0), sq = s->sumSq.exchange (0);
            const int n = s->count.exchange (0);
            auto v = object ({ { "peak", db (pk) }, { "rms", db (n > 0 ? std::sqrt (sq / (float) n) : 0.0f) }, { "in", db (s->inPeak.exchange (0)) } });
            o->setProperty (s->id, v);
        }
        const auto bus = [&] (std::atomic<float>& p) { return object ({ { "peak", db (p.exchange (0)) } }); }; // above 0: clipped
        return object ({ { "event", "levels" }, { "strips", var (o) }, { "bus", object ({ { "call", bus (engine->callPeak) }, { "voice", bus (engine->voicePeak) }, { "monitor", bus (engine->monPeak) } }) } });
    }

    // ---------- the backing track
    String track (const var& msg)
    {
        auto& t = engine->track;
        if (msg["unload"]) { t.load (nullptr, false); trackName = {}; return {}; }
        if (msg["load"].isString())
        {
            const File f (msg["load"].toString());
            std::unique_ptr<AudioFormatReader> reader (trackFormats.createReaderFor (f));
            if (reader == nullptr) return "can't read " + f.getFileName() + " (WAV, AIFF, FLAC, Ogg or MP3)";
            // as a jam clip's: a crafted header (4 GHz) would make the resampler allocate without bound; an empty file can't loop
            if (reader->lengthInSamples <= 0 || reader->sampleRate < 8000 || reader->sampleRate > 768000) return f.getFileName() + ": unsupported file (8 to 768 kHz, not empty)";
            t.load (reader.release(), msg.hasProperty ("loop") ? (bool) msg["loop"] : t.isLooping()); // stopped, at the start
            trackName = f.getFileName();
        }
        if (! t.loaded()) return "no track loaded";
        if (msg.hasProperty ("loop")) t.setLooping ((bool) msg["loop"]);
        if (msg.hasProperty ("volume")) t.gain = jlimit (0.0f, 1.0f, (float) msg["volume"]);
        if (msg.hasProperty ("seek")) t.seek ((double) msg["seek"]);
        if (msg.hasProperty ("play")) { if ((bool) msg["play"]) t.start(); else t.stop(); }
        return {};
    }
    var trackInfo()
    {
        auto& t = engine->track;
        if (! t.loaded()) return object ({ { "loaded", false } });
        return object ({ { "loaded", true }, { "name", trackName }, { "pos", t.position() }, { "dur", t.seconds() },
                         { "playing", t.isPlaying() }, { "loop", t.isLooping() }, { "volume", t.gain.load() },
                         { "syncMs", engine->trackDelay() / 48.0 } });
    }

    // ---------- the jam room
    String jam (const String& cmd, const var& msg)
    {
        auto& j = engine->jam;
        // a position (48 kHz samples, at most an hour: the timeline's end), or the fallback if missing; anything else -1,
        // which every caller refuses (checked before the cast: a huge double doesn't fit an int64)
        const auto pos = [&] (const var& v, int64 fallback) { return v.isVoid() ? fallback : num (v, 0, 48000.0 * 3600) ? (int64) (double) v : (int64) -1; };
        if (cmd == "state") return {};
        if (cmd == "tempo") // any of {bpm, beats, click, level, countIn}; all checked before any is set
        {
            const struct { const char* key; double lo, hi; bool whole; } ranges[] = { { "bpm", 20, 300, false }, { "beats", 1, 12, true },
                                                                                       { "level", 0, 1, false }, { "countIn", 0, 2, true } };
            for (auto& r : ranges)
            {
                if (msg.hasProperty (r.key) && ! num (msg[r.key], r.lo, r.hi, r.whole))
                    return String (r.key) + " must be " + (r.whole ? "a whole number " : "a number ") + String (r.lo) + "-" + String (r.hi);
            }
            if (msg.hasProperty ("click") && ! msg["click"].isBool()) return "click must be true or false";
            if (msg.hasProperty ("bpm")) j.bpm = (double) msg["bpm"];
            if (msg.hasProperty ("beats")) j.beats = (int) msg["beats"];
            if (msg.hasProperty ("level")) j.level = (float) msg["level"];
            if (msg.hasProperty ("countIn")) j.countIn = (int) msg["countIn"];
            if (msg.hasProperty ("click")) j.click = (bool) msg["click"];
            return {};
        }
        if (cmd == "play") { j.play(); return {}; }
        if (cmd == "stop") { j.stop(); return {}; }
        if (cmd == "mix")
        {
            auto* t = num (msg["track"], 0, Jam::MAX_TRACKS - 1, true) ? j.track ((int) msg["track"]) : nullptr;
            if (t == nullptr) return "no such track";
            if (msg.hasProperty ("eq")) if (const auto err = trackEq (*t, msg["eq"]); err.isNotEmpty()) return err; // before seq: a refusal leaves it even
            ++t->seq; // odd: the audio thread holds last block's gains until every value below is stored
            if (msg.hasProperty ("gain")) t->gain = jlimit (0.0f, Jam::GAIN_MAX, (float) msg["gain"]);
            if (mixStall > 0) Thread::sleep (std::exchange (mixStall, 0)); // tests: a message thread descheduled mid-mix
            if (msg.hasProperty ("pan")) t->pan = jlimit (-1.0f, 1.0f, (float) msg["pan"]);
            if (msg.hasProperty ("mute")) t->mute = (bool) msg["mute"];
            if (msg.hasProperty ("solo")) t->solo = (bool) msg["solo"];
            if (msg.hasProperty ("stereo")) t->stereo = (bool) msg["stereo"];
            ++t->seq;
            return {};
        }
        if (cmd == "arm")
        {
            // {takes: [{strip?, file}]}, or the one-take form {file} (the first strip); no take (file null): disarm
            Array<var> list;
            if (msg.hasProperty ("takes")) { if (! msg["takes"].isArray()) return "takes must be a list"; list = *msg["takes"].getArray(); }
            else if (! msg["file"].isVoid()) list.add (msg);
            if (list.isEmpty()) { j.disarm(); return j.isRecording() ? "recording" : String(); }
            const auto& adjust = msg["adjust"]; // signed samples added to the latency compensation ("recording offset")
            if (! adjust.isVoid() && ! num (adjust, -48000, 48000, true))
                return "adjust must be whole samples, -48000 to 48000";
            std::vector<Jam::Arm> arms;
            for (auto& t : list)
            {
                if (! t.isObject()) return "each take must be an object";
                auto* st = stripOf (t);
                if (st == nullptr) return "no such strip";
                for (auto& a : arms) if (a.strip == st) return "one take per strip";
                const auto file = t["file"].toString();
                if (! File::isAbsolutePath (file)) return "takes need absolute paths";
                if (! t["dry"].isVoid() && ! t["dry"].isBool()) return "dry must be true or false";
                arms.push_back ({ st, File (file), false, (bool) t["dry"] }); // the strip's Record a dry copy switch
            }
            return j.arm (arms, adjust.isVoid() ? 0 : (int) adjust);
        }
        if (cmd == "record")
        {
            if (! (bool) msg["on"]) { j.punchOut(); return {}; }
            if (! nullOpen && device() == nullptr) return "no device open";
            if (render != nullptr) render->stop(); // the take comes first: a render would compete with it for the CPU
            // each take lags the playhead by the round trip; a processed one also by its strip's plug-ins
            return j.record ([this] (const Strip& s) { return pathLatency (s); });
        }
        if (j.isRecording()) return "recording"; // the timeline is locked while a take records
        if (cmd == "seek")
        {
            const auto p = pos (msg["pos"], -1);
            if (p < 0) return "pos must be a sample position (0 or more)";
            j.seek (p);
            return {};
        }
        if (cmd == "loop")
        {
            const auto s = pos (msg["start"], 0), e = pos (msg["end"], 0);
            if (msg.hasProperty ("end") && (s < 0 || e - s < 4800)) return "a loop is at least 0.1 s (4800 samples)";
            j.setLoop (s, msg.hasProperty ("end") ? e : 0); // no end: off
            return {};
        }
        if (cmd == "load")
        {
            // {tracks: [{gain?, pan?, mute?, solo?, stereo?, clips: [{file, start, in?, length?, gain?, fadeIn?, fadeOut?}]}]},
            // positions in 48 kHz samples
            const auto* ts = msg["tracks"].getArray();
            if (ts == nullptr) return "tracks must be a list";
            if (ts->size() > Jam::MAX_TRACKS) return String (Jam::MAX_TRACKS) + " tracks at most";
            Jam::Tracks tracks;
            int clips = 0;
            for (auto& tv : *ts)
            {
                if (! tv.isObject()) return "each track must be an object";
                if (tv.hasProperty ("clips") && ! tv["clips"].isArray()) return "clips must be a list";
                auto t = std::make_unique<JamTrack>();
                t->gain = jlimit (0.0f, Jam::GAIN_MAX, tv.hasProperty ("gain") ? (float) tv["gain"] : 1.0f);
                t->pan = jlimit (-1.0f, 1.0f, (float) tv["pan"]);
                t->mute = (bool) tv["mute"]; t->solo = (bool) tv["solo"];
                t->stereo = ! tv.hasProperty ("stereo") || (bool) tv["stereo"];
                if (tv.hasProperty ("eq")) if (const auto err = trackEq (*t, tv["eq"]); err.isNotEmpty()) return err;
                const auto lr = balance (t->gain, t->pan);
                t->l = lr[0]; t->r = lr[1]; // no ramp in the first block
                const auto* cs = tv["clips"].getArray();
                for (int k = 0; cs != nullptr && k < cs->size(); ++k)
                {
                    const auto& cv = (*cs)[k];
                    if (! cv.isObject()) return "each clip must be an object";
                    if (++clips > 512) return "512 clips at most";
                    const auto path = cv["file"].toString();
                    if (! File::isAbsolutePath (path)) return "clip files need absolute paths";
                    auto c = std::make_unique<JamClip>();
                    c->reader.reset (trackFormats.createReaderFor (File (path)));
                    if (c->reader == nullptr || c->reader->sampleRate <= 0) return "can't read " + File (path).getFileName() + " (WAV, AIFF, FLAC, Ogg or MP3)";
                    // a crafted header (4 GHz, many channels) would make the resampler allocate and read without bound
                    if (c->reader->sampleRate < 8000 || c->reader->sampleRate > 768000 || c->reader->numChannels < 1 || c->reader->numChannels > 32)
                        return File (path).getFileName() + ": unsupported file (8 to 768 kHz, up to 32 channels)";
                    const auto rate = c->reader->sampleRate;
                    const auto len = (int64) ((double) c->reader->lengthInSamples * 48000.0 / rate); // at 48 kHz
                    c->start = pos (cv["start"], 0);
                    c->in = pos (cv["in"], 0);
                    const auto want = pos (cv["length"], len);
                    if (c->start < 0 || c->in < 0 || want <= 0) return File (path).getFileName() + ": start, in and length must be positions";
                    c->length = jmin (want, len - c->in); // cut at the file's real end (a page's length can be off by a sample or more)
                    const auto& gain = cv["gain"];
                    if (! gain.isVoid() && ! num (gain, 0, 4)) return "a clip's gain is 0 to 4";
                    if (! gain.isVoid()) c->gain = (float) (double) gain;
                    c->dry = (bool) cv["dry"];
                    for (auto* f : { "fadeIn", "fadeOut" })
                        if (cv.hasProperty (f) && ! num (cv[f], 0, 48000.0 * 3600, true)) return "fades are whole samples, 0 to an hour";
                    c->fadeIn = pos (cv["fadeIn"], 0); c->fadeOut = pos (cv["fadeOut"], 0);
                    // within the length asked for (a length past the file's end is cut above; the ramps still hold)
                    if (c->fadeIn < 0 || c->fadeOut < 0 || c->fadeIn + c->fadeOut > want) return "fades are 0 or more samples, together at most the clip's length";
                    if (c->length <= 0) continue; // starts at or past the file's end: nothing to play, and the rest of the song still loads
                    if (rate != 48000.0)
                    {
                        c->source = std::make_unique<AudioFormatReaderSource> (c->reader.get(), false);
                        c->resampler = std::make_unique<ResamplingAudioSource> (c->source.get(), false, 2);
                        c->resampler->setResamplingRatio (rate / 48000.0);
                        c->resampler->prepareToPlay (Jam::CHUNK, 48000.0);
                    }
                    t->clips.push_back (std::move (c));
                }
                tracks.push_back (std::move (t));
            }
            j.setTracks (std::move (tracks)); // stops; the old ones are freed here
            return {};
        }
        return "unknown command: jam." + cmd;
    }

    // ---------- the device
    String open (const var& msg)
    {
        closeDevice();
        const auto type = msg["type"].toString();
        const double rate = msg.hasProperty ("rate") ? (double) msg["rate"] : 48000.0;
        const int buffer = msg.hasProperty ("buffer") ? (int) msg["buffer"] : 64;
        if (rate != 48000.0) return "only 48000 Hz is supported (the call runs at 48 kHz)";
        if (buffer < 16 || buffer > 4096) return "buffer must be 16-4096 frames";
        if (type == "null")
        {
            // tests: made-up latency terms per direction ({in, out}: {device, safety, stream}), a device whose JUCE figure
            // (a buffer each way) misses them; inputs 3-4 come back after the real sum, placement uses pf-host's figure
            const auto& lat = msg["latency"];
            if (! lat.isVoid() && ! getCommandLineParameterArray().contains ("--test")) return "latency is for tests only";
            int extra[2] {}, full[2] {};
            for (int k = 0; k < 2; ++k)
            {
                const auto& v = lat[k == 0 ? "in" : "out"];
                int t[3] {};
                static const char* const terms[] { "device", "safety", "stream" };
                for (int j = 0; j < 3; ++j)
                    if (const auto& x = v[terms[j]]; ! x.isVoid())
                    {
                        if (! x.isInt() || (int) x < 0 || (int) x > 12000) return "latency terms are 0-12000 samples";
                        t[j] = (int) x;
                    }
                extra[k] = t[0] + t[1] + t[2];
                full[k] = fullLatency (t[0], t[1], t[2], 48000.0, 48000.0, buffer); // never under JUCE's buffer: terms are >= 0
            }
            engine->setLatency (full[0], full[1]);
            engine->startClock (rate, buffer, 2 * buffer + extra[0] + extra[1], buffer + extra[1]);
            nullOpen = true; nullBuffer = buffer;
        }
        else if (type.startsWith ("Windows Audio"))
        {
            // WASAPI (a device with no ASIO driver): opened here, not by the device manager, which would pick the Windows
            // mixer's rate; asked for exactly 48 kHz, shared mode gets it from Windows' resampler (JUCE asks for
            // AUTOCONVERTPCM), exclusive and low-latency modes only if the device runs at 48 kHz (else this fails and
            // main.js tries shared). One mode for both sides: JUCE has no exclusive input with a shared output.
            auto* t = deviceType (type);
            if (t == nullptr) return "no device type " + type;
            t->scanForDevices();
            const auto in = msg["device"].toString(), out = msg.hasProperty ("output") ? msg["output"].toString() : in;
            if (! t->getDeviceNames (true).contains (in)) return "No such device: " + in;
            if (! t->getDeviceNames (false).contains (out)) return "No such device: " + out;
            own.reset (t->createDevice (out, in));
            if (own == nullptr) return "can't open " + in;
            ownType = t; ownIn = in; ownOut = out; // to notice it unplugged (changeListenerCallback)
            int size = -1; // the nearest the mode offers (shared: the mixer's period)
            for (auto s : own->getAvailableBufferSizes()) if (size < 0 || std::abs (s - buffer) < std::abs (size - buffer)) size = s;
            if (size < 0) size = buffer;
            BigInteger all; all.setRange (0, 64, true);
            if (auto err = own->open (all, all, 48000.0, size); err.isNotEmpty()) { own = nullptr; return err; }
            if (own->getCurrentSampleRate() != 48000.0) { const auto r = own->getCurrentSampleRate(); own = nullptr; return "the device runs at " + String (r) + " Hz, not 48000"; }
            own->start (engine.get());
        }
        else
        {
            devices.getAvailableDeviceTypes(); // creates them
            devices.setCurrentAudioDeviceType (type, true);
            if (devices.getCurrentDeviceTypeObject() == nullptr || devices.getCurrentDeviceTypeObject()->getTypeName() != type)
                return "no device type " + type;
            auto setup = devices.getAudioDeviceSetup();
            setup.inputDeviceName = msg["device"].toString();
            setup.outputDeviceName = msg.hasProperty ("output") ? msg["output"].toString() : setup.inputDeviceName;
            setup.sampleRate = rate;
            setup.bufferSize = buffer;
            setup.useDefaultInputChannels = setup.useDefaultOutputChannels = false;
            setup.inputChannels.clear(); setup.inputChannels.setRange (0, 64, true); // every channel: picking another needs no reopen
            setup.outputChannels.clear(); setup.outputChannels.setRange (0, 64, true);
            if (auto err = devices.setAudioDeviceSetup (setup, true); err.isNotEmpty()) return err;
            auto* d = devices.getCurrentAudioDevice();
            if (d == nullptr) return "no device open";
            if (d->getCurrentSampleRate() != 48000.0) { const auto r = d->getCurrentSampleRate(); devices.closeAudioDevice(); return "the device runs at " + String (r) + " Hz, not 48000"; }
            ownIn = setup.inputDeviceName; ownOut = setup.outputDeviceName; // to notice it unplugged (changeListenerCallback)
            engine->inName = ownIn; engine->outName = ownOut; // before its audioDeviceAboutToStart
            devices.addAudioCallback (engine.get());
        }
        startTimer (50);
        return {};
    }

    String route (const var& msg)
    {
        const auto* ins = msg["inputs"].getArray();
        const auto* outs = msg["outputs"].getArray();
        const int i0 = ins && ins->size() > 0 ? (int) (*ins)[0] : 0, i1 = ins && ins->size() > 1 ? (int) (*ins)[1] : -1;
        const int o0 = outs && outs->size() > 0 ? (int) (*outs)[0] : 0;
        if (i0 < 0 || i0 > 95 || i1 < -1 || i1 > 95 || o0 < 0 || o0 > 63) return "no such channel";
        auto* st = stripOf (msg); // the inputs of {strip}, else the first strip (the one-strip protocol)
        if (st == nullptr) return "no such strip";
        st->in0 = i0; st->in1 = i1;
        engine->setOutput (o0);
        return {};
    }

    // ---------- the aux device: {type, device} opens it input-only at 48 kHz (closing any other); {off: true} closes it
    String openAux (const var& msg)
    {
        closeAux();
        if ((bool) msg["off"]) return {};
        const auto type = msg["type"].toString(), name = msg["device"].toString();
        auto a = std::make_unique<Aux>();
        a->name = name.isNotEmpty() ? name : "Null (test tone)";
        if (type == "null")
        {
            a->block = a->inLatency = 256; // like a built-in mic's buffer
            if (msg.hasProperty ("rate")) // a mic at another rate (tests: 44100)
            {
                a->rate = (double) msg["rate"];
                if (! (a->rate >= 32000 && a->rate <= 96000)) return "rate must be 32000-96000";
                a->base = a->rate / 48000.0;
            }
            if (msg.hasProperty ("tone")) a->tone = jlimit (20.0, a->rate / 2 - 100, (double) msg["tone"]); // tests: aliasing
            a->names = { "330 Hz", "440 Hz + Out 1" };
            a->simIns.setSize (2, a->block);
        }
        else
        {
            auto* t = deviceType (type);
            if (t == nullptr) return "no device type " + type;
            t->scanForDevices();
            if (! t->getDeviceNames (true).contains (name)) return "no input device " + name;
            a->device.reset (t->createDevice ({}, name));
            if (a->device == nullptr) return "can't open " + name;
            BigInteger ins;
            ins.setRange (0, jmin (32, a->device->getInputChannelNames().size()), true);
            // Windows audio shared: Windows converts to the 48 kHz asked and never changes the device; anything else (CoreAudio)
            // is opened at its own rate (0: JUCE keeps the nominal rate; asking 48 kHz would switch the mic system-wide, for
            // every app, and leave it switched)
            const bool shared = type.startsWith ("Windows Audio");
            if (auto err = a->device->open (ins, {}, shared ? 48000.0 : 0.0, mainBlock()); err.isNotEmpty()) return err;
            a->rate = a->device->getCurrentSampleRate();
            if (a->rate < 32000 || a->rate > 96000) return name + " runs at " + String (a->rate / 1000.0, 1) + " kHz: set it to 48 kHz in Audio MIDI Setup";
            a->base = a->rate / 48000.0;
            const auto names = a->device->getInputChannelNames();
            for (int i = 0; i < jmin (32, names.size()); ++i) // an aggregate device may name two channels alike: numbered
                a->names.add (names.indexOf (names[i]) != i || names.indexOf (names[i], false, i + 1) >= 0 ? names[i] + " (" + String (i + 1) + ")" : names[i]);
            a->block = a->device->getCurrentBufferSizeSamples();
            a->inLatency = a->device->getInputLatencyInSamples();
#if JUCE_MAC
            if (type == "CoreAudio") a->inLatency = jmax (a->inLatency, macLatency (name, true, a->block, a->rate));
#endif
        }
        a->channels = jmax (1, a->names.size());
        a->ring.setSize (a->channels, Aux::RING);
        a->setLowpass();
        a->ring.clear();
        engine->setAux (a.get());
        if (a->device) a->device->start (a.get());
        aux = std::move (a);
        auxBlocks = -1;
        return {};
    }
    void closeAux()
    {
        if (! aux) return;
        engine->setAux (nullptr);
        aux = nullptr; // stops its device or clock
    }
    int mainBlock()
    {
        auto* d = device();
        return nullOpen ? nullBuffer : d ? d->getCurrentBufferSizeSamples() : 64;
    }
    // The aux path's delay, in place of the main input latency: its input latency and the FIFO's (its smoothed fill, or
    // the target before it runs: a drift at the ratio's limit holds it above the target; less the engine's block read at
    // once, plus half an aux block: on average that long since its last block arrived)
    int auxLatency()
    {
        const int n = mainBlock();
        const double fill = aux->fillNow > 0 ? (double) aux->fillNow : (double) aux->target (n);
        return (int) std::lround ((aux->inLatency + fill + aux->block / 2.0) / aux->base) - n; // its samples to 48 kHz ones
    }
    // What a strip's input lags the playhead by: the driver's in + out, or (on the aux device) main out + the aux path.
    int pathLatency (const Strip& s)
    {
        if (! aux || s.in0 < Engine::AUX_BASE) return engine->getDeviceLatency();
        return engine->getOutputLatency() + auxLatency();
    }

    void closeDevice()
    {
        stopTimer();
        engine->stopClock();
        engine->setMonitor (false); // a reopened device starts silent: the app turns it on again
        engine->track.stop();
        engine->jam.stop(); // a take under way is kept, up to here
        nullOpen = false;
        if (own != nullptr) { own->stop(); own = nullptr; } // closes it
        devices.removeAudioCallback (engine.get());
        devices.closeAudioDevice();
    }
    AudioIODevice* device() { return own != nullptr ? own.get() : devices.getCurrentAudioDevice(); }
    AudioIODeviceType* deviceType (const String& name)
    {
        for (auto* x : devices.getAvailableDeviceTypes()) if (x->getTypeName() == name) return x;
        return nullptr;
    }

    // the main device's, plus the inputs with the aux device's after them
    var deviceInfo()
    {
        auto v = mainInfo();
        auto* o = v.getDynamicObject();
        Array<var> names;
        if (auto* a = o->getProperty ("inputNames").getArray()) names = *a;
        const int mainIns = names.size();
        if (aux) for (auto& n : aux->names) names.add (aux->name + ": " + n);
        o->setProperty ("inputNames", names);
        o->setProperty ("mainInputs", mainIns);
        o->setProperty ("aux", aux ? var (aux->name) : var());
        o->setProperty ("auxLatencySamples", aux ? auxLatency() : 0);
        return v;
    }
    var mainInfo()
    {
        Array<var> sizes, ins, outs;
        if (nullOpen)
        {
            for (int c = 1; c <= Engine::NULL_CH; ++c) { ins.add (c <= 2 ? "Test tone " + String (c) : "Loopback " + String (c - 2)); outs.add ("Out " + String (c)); }
            return object ({ { "type", "null" }, { "name", "Null (test tone)" }, { "rate", 48000 }, { "buffer", nullBuffer }, { "inLatency", inLatency() }, { "outLatency", engine->getOutputLatency() },
                             { "bufferSizes", Array<var> { 64, 128, 256 } }, { "inputNames", ins }, { "outputNames", outs },
                             { "roundTripMs", latencyMs() } });
        }
        auto* d = device();
        if (d == nullptr) return object ({});
        for (auto s : d->getAvailableBufferSizes()) sizes.add (s);
        for (auto& n : d->getInputChannelNames()) ins.add (n);
        for (auto& n : d->getOutputChannelNames()) outs.add (n);
        return object ({ { "type", d->getTypeName() }, { "name", d->getName() }, { "rate", d->getCurrentSampleRate() },
                         { "buffer", d->getCurrentBufferSizeSamples() }, { "bufferSizes", sizes }, { "inputNames", ins }, { "outputNames", outs },
                         { "inLatency", inLatency() }, { "outLatency", engine->getOutputLatency() },
                         { "roundTripMs", latencyMs() } });
    }

    // What the driver reports for in + out plus every plug-in's own latency (not a cable measurement).
    double latencyMs()
    {
        const int pl = strips[0]->in0 >= JAM_BASE ? 0 : strips[0]->latency(); // the first strip's plug-ins (a jam-input one's are read ahead for)
        return nullOpen || device() ? (engine->getDeviceLatency() + pl) * 1000.0 / 48000.0 : 0.0;
    }
    int inLatency() { return engine->getDeviceLatency() - engine->getOutputLatency(); }

    var stats()
    {
        auto v = engine->take();
        auto* o = v.getDynamicObject();
        auto* d = device();
        o->setProperty ("open", nullOpen || d != nullptr);
        o->setProperty ("roundTripMs", latencyMs());
        o->setProperty ("pluginLatencySamples", strips[0]->in0 >= JAM_BASE ? 0 : strips[0]->latency()); // as latencyMs
        Array<var> st; // per strip: its rack's plug-ins and their latency
        for (auto& s : strips)
            st.add (object ({ { "id", s->id }, { "plugins", (int) s->chain.size() }, { "latencySamples", s->latency() } }));
        o->setProperty ("strips", st);
        o->setProperty ("trackDelaySamples", engine->trackDelay());
        o->setProperty ("trackUnderruns", engine->track.underruns.load()); // since launch: the backing track's reader fell behind
        o->setProperty ("buffer", nullOpen ? nullBuffer : d ? d->getCurrentBufferSizeSamples() : 0);
        o->setProperty ("dropouts", nullOpen ? 0 : own != nullptr ? jmax (0, own->getXRunCount()) : devices.getXRunCount()); // since the device opened
        o->setProperty ("cpu", nullOpen ? 0.0 : devices.getCpuUsage());
        o->setProperty ("aux", aux ? object ({ { "underruns", aux->underruns.load() }, { "overruns", aux->overruns.load() },
                                               { "fill", std::round (aux->fillNow.load()) }, { "ratio", aux->ratioNow.load() }, { "steer", aux->steerNow.load() },
                                               { "in", aux->framesIn.load() }, { "out", aux->framesOut.load() }, { "rate", aux->rate } }) : var());
        return v;
    }

    var list()
    {
        Array<var> types;
        for (auto* t : devices.getAvailableDeviceTypes())
        {
            t->scanForDevices();
            Array<var> ins, outs;
            for (auto& n : t->getDeviceNames (true)) ins.add (n);
            for (auto& n : t->getDeviceNames (false)) outs.add (n);
            types.add (object ({ { "type", t->getTypeName() }, { "inputs", ins }, { "outputs", outs } }));
        }
        // the null device; the null aux device (aux {type: "null"}: an input beside it, on its own clock) only as an input
        types.add (object ({ { "type", "null" }, { "inputs", Array<var> { "Null (test tone)", "Null aux (test tones)" } }, { "outputs", Array<var> { "Null (test tone)" } } }));
        return types;
    }

    // ---------- render (see Render): checked here, the instrument made and prepared here, run on its own thread; one at a time
    String startRender (const var& msg)
    {
        if (render != nullptr) return "a render is running";
        if (engine->jam.isRecording()) return "Bounce after the take"; // it would compete with the take for the CPU
        const double HOUR = 48000.0 * 3600;
        auto r = std::make_unique<Render>();
        r->id = msg["render"].toString();
        if (r->id.isEmpty() || r->id.length() > 100) return "render needs an id";
        const auto path = msg["file"].toString();
        r->file = File::isAbsolutePath (path) ? File (path) : File();
        if (! (r->file.hasFileExtension ("flac") || r->file.hasFileExtension ("wav"))) return "file must be an absolute .flac or .wav path";
        if (r->file.exists() || Jam::recPath (r->file).exists()) return "file exists";
        if (! num (msg["length"], 1, HOUR, true)) return "length must be whole samples, 1 to an hour";
        if (msg.hasProperty ("pre") && ! num (msg["pre"], 0, 2 * 48000, true)) return "pre must be whole samples, 0 to 2 s";
        if (msg.hasProperty ("tail") && ! num (msg["tail"], 0, 10 * 48000, true)) return "tail must be whole samples, 0 to 10 s";
        if (msg.hasProperty ("rt") && ! msg["rt"].isBool()) return "rt must be true or false";
        r->length = (int64) msg["length"];
        r->rt = (bool) msg["rt"];
        if (msg["source"].isObject()) // a rebounce: a file through a rack
        {
            if (const auto err = rebounce (*r, msg["source"], msg["chain"]); err.isNotEmpty()) return err;
        }
        else if (const auto err = bounce (*r, msg); err.isNotEmpty()) return err;
        r->pre = msg.hasProperty ("pre") ? (int64) msg["pre"] : 24000; // 0.5 s: plug-in warm-up
        r->tailMax = msg.hasProperty ("tail") ? (int64) msg["tail"] : 10 * 48000;
        for (auto* p : { r->proc.get() }) if (p != nullptr) { p->setNonRealtime (! r->rt); p->prepareToPlay (48000, Render::BLOCK); }
        for (auto& p : r->chain) { p->setNonRealtime (! r->rt); p->prepareToPlay (48000, Render::BLOCK); }
        r->done = [this] (Render* x)
        {
            if (render.get() != x) return;
            if (render->proc) render->proc->releaseResources();
            for (auto& p : render->chain) p->releaseResources();
            const auto v = render->result;
            render = nullptr; // the instrument is freed here, on the message thread
            emit (v); // only now: the next render may start
        };
        render = std::move (r);
        render->begin();
        return {};
    }
    // a rebounce's source {file (absolute, 48 kHz, 1 or 2 channels), in?} and chain [{uid: builtin:<name> | a scanned
    // plug-in's (with its file) | amp (TONE3000, found as load finds it), state?: base64}], in order
    String rebounce (Render& r, const var& source, const var& chain)
    {
        const auto path = source["file"].toString();
        if (! File::isAbsolutePath (path)) return "source.file must be an absolute path";
        r.src.reset (trackFormats.createReaderFor (File (path)));
        if (r.src == nullptr) return File (path).getFileName() + ": not an audio file";
        // shortcut: 48 kHz sources only (takes are); resample like jam.load's clips if imports at other rates need it
        if (r.src->sampleRate != 48000.0 || r.src->numChannels < 1 || r.src->numChannels > 2) return File (path).getFileName() + ": a rebounce plays a 48 kHz mono or stereo file";
        if (source.hasProperty ("in") && ! num (source["in"], 0, (double) r.src->lengthInSamples - 1, true)) return "source.in must be a sample of the file";
        r.srcIn = source.hasProperty ("in") ? (int64) source["in"] : 0;
        r.length = jmin (r.length, r.src->lengthInSamples - r.srcIn); // cut at the file's end
        const auto* a = chain.getArray();
        if (a == nullptr || a->size() > 13) return "chain must be a list of up to 13 effects";
        for (auto& e : *a)
        {
            const auto uid = e["uid"].toString();
            String err;
            std::unique_ptr<AudioProcessor> p;
            if (uid.startsWith ("builtin:")) p = pfFx (uid);
            else
            {
                OwnedArray<PluginDescription> found;
                const auto f = uid == "amp" ? findPlugin().getFullPathName() : e["file"].toString();
                if (auto* d = typeIn (found, f, uid == "amp" ? String() : uid, false)) p = formats.createPluginInstance (*d, 48000.0, Render::BLOCK, err);
                else err = uid == "amp" ? "TONE3000 plug-in not installed" : "no plug-in in " + f;
            }
            if (! p) return err.isNotEmpty() ? err : "no built-in effect " + uid;
            Engine::stereoBuses (*p);
            if (e.hasProperty ("state"))
            {
                MemoryOutputStream mo;
                if (! Base64::convertFromBase64 (mo, e["state"].toString())) return "state is not base64";
                p->setStateInformation (mo.getData(), (int) mo.getDataSize());
            }
            r.chain.push_back (std::move (p));
        }
        return {};
    }
    // a bounce's notes and sound (an instrument)
    String bounce (Render& r1, const var& msg)
    {
        const double HOUR = 48000.0 * 3600;
        auto* r = &r1;
        const auto* a = msg["notes"].getArray();
        if (a == nullptr || a->size() % 4 || a->size() > 4096 * 4) return "notes must be [on, length, key, velocity, ...], up to 4096 notes";
        for (int i = 0; i < a->size(); i += 4)
        {
            const auto& n = *a;
            if (! num (n[i], 0, HOUR, true) || ! num (n[i + 1], 1, HOUR, true) || ! num (n[i + 2], 0, 127, true) || ! num (n[i + 3], 1, 127, true))
                return "a note is on and length (samples), key 0-127, velocity 1-127";
            for (int j = 0; j < 4; ++j) r->notes.push_back ((int64) n[i + j]);
        }
        const auto& s = msg["sound"];
        if (const int kind = PfSynth::kindOf (s["kind"].toString()); kind >= 0) r->proc = std::make_unique<PfSynth> ((PfSynth::Kind) kind);
        else if (s["plugin"].isObject())
        {
            OwnedArray<PluginDescription> found;
            auto* d = typeIn (found, s["plugin"]["file"].toString(), s["plugin"]["uid"].toString(), true);
            if (d == nullptr) return "no instrument in " + s["plugin"]["file"].toString();
            String err;
            auto p = formats.createPluginInstance (*d, 48000.0, Render::BLOCK, err);
            if (! p) return "the instrument failed to load: " + err;
            auto layout = p->getBusesLayout(); // no inputs and a stereo main out, if it takes that (else its own)
            for (auto& b : layout.inputBuses) b = AudioChannelSet::disabled();
            if (! layout.outputBuses.isEmpty()) layout.outputBuses.getReference (0) = AudioChannelSet::stereo();
            p->setBusesLayout (layout);
            if (s.hasProperty ("state"))
            {
                MemoryOutputStream mo;
                if (! Base64::convertFromBase64 (mo, s["state"].toString())) return "state is not base64";
                p->setStateInformation (mo.getData(), (int) mo.getDataSize());
            }
            r->proc = std::move (p);
        }
        else return "sound must be {kind: keys | bass | pad | drums} or {plugin: {file, uid?}, state?}";
        return {};
    }

    // ---------- plug-in scan (pf-host --scan, its own process)
    void scan (FILE* out, const StringArray& args)
    {
        auto line = [out] (const var& v) { std::fprintf (out, "%s\n", JSON::toString (v, true).toRawUTF8()); std::fflush (out); };
        StringArray skip;
        for (int i = 0; i + 1 < args.size(); ++i) if (args[i] == "--skip") skip.add (args[i + 1]);
        VST3PluginFormat vst3;
        for (auto& file : vst3.searchPathsForPlugins (vst3.getDefaultLocationsToSearch(), true, false))
        {
            if (skip.contains (file)) continue;
            line (object ({ { "scanning", file } })); // main.js blames this file if we die or hang now
            OwnedArray<PluginDescription> found;
            vst3.findAllTypesForFile (found, file);
            for (auto* d : found) // effects (some report no buses until loaded) and instruments (inst); cid: the same on every computer
                if (d->isInstrument || d->numInputChannels > 0 || d->category.startsWith ("Fx"))
                    line (object ({ { "plugin", object ({ { "name", d->name }, { "vendor", d->manufacturerName }, { "category", d->category },
                                                          { "file", d->fileOrIdentifier }, { "uid", d->createIdentifierString() },
                                                          { "inst", d->isInstrument }, { "cid", String::toHexString (d->uniqueId) } }) } }));
        }
        line (object ({ { "done", true } }));
    }

    void timerCallback() override
    {
        // the device moved off 48 kHz (Windows' mixer rate, an ASIO driver's or CoreAudio's rate set by another app: the call
        // would drift), or stopped (a WASAPI device unplugged, an ASIO driver whose reset failed to reopen it): closed and said,
        // so the app shows it and can reopen it. Here on the message thread, like JUCE's ASIO reset (close + open in one call)
        // and our open/closeDevice (this timer runs only while a device is open; the null device has none: device() is null)
        if (auto* d = device(); d != nullptr && (! d->isOpen() || d->getCurrentSampleRate() != 48000.0)) { closeDevice(); return lost(); }
        if (stripsSent && meters) emit (levels()); // 20x a second, once the app speaks strips (today's page re-renders on any unknown event)
        if (++ticks % 20 == 0 && aux) // the aux device: no callbacks for a second (unplugged), or another app moved its rate
        {                                 // (the resampler's ratio would be wrong): closed, and said (main reopens it once)
            const auto b = aux->blocks.load();
            const double r = aux->device ? aux->device->getCurrentSampleRate() : aux->rate;
            const bool dead = b == auxBlocks || (aux->device && ! aux->device->isOpen()), moved = ! dead && r != aux->rate;
            auxBlocks = b;
            if (dead || moved) { const auto name = aux->name; closeAux(); emit (object ({ { "event", "aux" }, { "lost", name }, { "rate", moved ? var (r) : var() } })); }
        }
        if (ticks % 5) return;
        if (engine->track.loaded()) { auto v = trackInfo(); v.getDynamicObject()->setProperty ("event", "track"); emit (v); } // 4x a second
        if (engine->jam.loaded()) { auto v = engine->jam.info(); v.getDynamicObject()->setProperty ("event", "jam"); emit (v); }
        if (ticks % 20) return;
        auto v = stats();
        v.getDynamicObject()->setProperty ("event", "stats");
        emit (v);
    }

    // The interface was unplugged or its driver stopped: say so (the app shows it and may reopen).
    void changeListenerCallback (ChangeBroadcaster*) override
    {
        // a WASAPI device whose input or output left its type's list (unplugged): the manager doesn't know it
        if (own != nullptr && (! ownType->getDeviceNames (true).contains (ownIn) || ! ownType->getDeviceNames (false).contains (ownOut))) { own = nullptr; return lost(); }
        // the manager's device: gone, or swapped for the default one (JUCE reopens the built-in mic and speakers when the
        // interface leaves, with our engine still attached: a laptop mic into its speakers)
        if (isTimerRunning() && ! nullOpen && own == nullptr)
            if (const auto s = devices.getAudioDeviceSetup(); device() == nullptr || s.inputDeviceName != ownIn || s.outputDeviceName != ownOut) { closeDevice(); lost(); }
    }
    void lost()
    {
        stopTimer();
        engine->jam.stop();
        emit (object ({ { "event", "closed" } }));
    }

    AudioPluginFormatManager formats;
    AudioFormatManager trackFormats;
    AudioDeviceManager devices;
    std::unique_ptr<AudioIODevice> own; // a WASAPI device (open): pf-host's own, not the manager's
    AudioIODeviceType* ownType = nullptr; // its type (the manager's) and names (also the manager's device's names)
    String ownIn, ownOut;
    std::unique_ptr<Engine> engine;
    std::unique_ptr<Aux> aux; // after the engine: destroyed (stopped) first
    std::vector<std::unique_ptr<Strip>> strips; // the console, in order (at least one)
    bool stripsSent = false; // false: the one-strip protocol (one strip, "main", routed by route)
    int mixStall = 0; // pf-host.test.js only (mixStall): the next mix or jam.mix sleeps this many ms after storing its gain
    bool meters = true; // the levels events: the app turns them off while no meter shows (an older app never does)
    int lastId = 0, ticks = 0;
    int64 auxBlocks = -1; // the aux device's callbacks at the last check
    std::map<Slot*, std::unique_ptr<EditorWindow>> editors;
    std::unique_ptr<Render> render; // the one running
    String trackName;
    bool nullOpen = false;
    int nullBuffer = 64;
};

START_JUCE_APPLICATION (App)
