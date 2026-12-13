// pf-host: Ping Floyd's native guitar engine, a helper process that Electron's main.js runs (desktop only).
// It opens an audio interface (ASIO on Windows, CoreAudio on macOS) and runs the guitar input through a rack of
// hosted VST3 plug-ins in the driver callback: PRE effects -> the amp (TONE3000's plug-in, which the user installs;
// optional; on macOS its AU if there's no VST3) -> POST effects. It plays the result on an output pair of the
// interface when monitoring is on (hearing yourself at the driver's latency), mixes a backing track in after the rack,
// and sends both to the call: the track there is delayed by the round trip (driver in + out + plug-ins), so friends
// hear it in time with what you played to it.
//
// Protocol (one JSON object per line):
//   stdin   commands  {"id": 1, "cmd": "open", ...}; closing stdin quits cleanly
//   stderr  replies   {"id": 1, "ok": true, ...} / {"id": 1, "ok": false, "error": "..."}
//           events    {"event": "ready" | "stats" | "editor" | "closed" | "error" | "track", ...}
//   stdout  PCM only: the processed stereo, 16-bit 48 kHz interleaved, 10 ms chunks (renderer/app-audio.js's format)
// Commands: list; open {type, device, output?, rate, buffer} (every channel); route {inputs: [i] | [i, i+1], outputs: [o, o+1]};
//   close; load {path?} (the amp); amp {on}; add {side: "pre" | "post", index, file, uid}; remove {slot}; move {slot, side,
//   index}; bypass {slot, on}; rack; editor {slot?, show}; getState {slot?}; setState {slot?, state}; monitor {on, guitar?};
//   track {load?: path, play?, seek?: s, loop?, volume?: 0-1, unload?}; stats; quit. Slot 0 (or none) is the amp.
// pf-host --scan [--skip <file>]...: lists the VST3 effects in the standard folders as JSON lines on stdout
//   ({"scanning": file}, then {"plugin": {...}} per effect, then {"done": true}) and quits. main.js runs it as its own
//   process with a timeout, so a plug-in that crashes or hangs while scanned never takes down the engine or the call.
// Device type "null" has no audio I/O: an internal clock, 4 inputs and 4 outputs (tests, CI). Inputs 1-2 are quiet test
// tones (110 and 220 Hz); inputs 3-4 are outputs 1-2 coming back after the reported round trip (in + out latency, one
// buffer each), like a player playing along exactly in time to what they hear.
// Licence: AGPLv3 (see ../LICENSE.md): JUCE under its AGPLv3 option, the ASIO SDK under GPLv3.
#define _CRT_SECURE_NO_WARNINGS // _open for NUL below
#include <JuceHeader.h>
#include <cstdio>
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

static void emit (const var& v) { std::fprintf (stderr, "%s\n", JSON::toString (v, true).toRawUTF8()); std::fflush (stderr); }

static var object (std::initializer_list<std::pair<const char*, var>> props)
{
    auto* o = new DynamicObject();
    for (auto& [k, v] : props) o->setProperty (k, v);
    return var (o);
}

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

// A hosted plug-in in the rack. Owned by App; the audio thread only sees the chain of pointers (Engine::chain).
struct Slot
{
    int id = 0;
    String uid, name;
    std::unique_ptr<AudioPluginInstance> plugin;
    std::atomic<bool> bypass { false };
};

class Engine final : public AudioIODeviceCallback, private Thread
{
public:
    explicit Engine (FILE* pcmOut) : Thread ("pf-feed"), out (pcmOut) { startThread (Thread::Priority::high); readAhead.startThread (Thread::Priority::high); }
    ~Engine() override { stopClock(); transport.setSource (nullptr); stopThread (2000); }

    // A new chain (built and prepared on the message thread) goes on air under the lock; the audio thread skips one
    // block if it's busy. The old vector is freed by the caller, off the audio thread.
    void setChain (std::vector<Slot*> c)
    {
        int ch = 2;
        for (auto* s : c) ch = jmax (ch, s->plugin->getTotalNumInputChannels(), s->plugin->getTotalNumOutputChannels());
        const ScopedLock sl (lock);
        std::swap (chain, c);
        if (ch > work.getNumChannels()) work.setSize (ch, jmax (block, 1), true, false, true);
    }
    // Prepares a plug-in for the running device, before it goes into the chain (message thread).
    void prepareSlot (Slot& s)
    {
        s.plugin->enableAllBuses();
        // (no setRateAndBufferSizeDetails first: JUCE's VST3 prepareToPlay then thinks it already runs at that size and skips)
        s.plugin->prepareToPlay (rate, jmax (block, 64));
    }
    int latencySamples() // message thread, which alone writes the chain: no lock (holding it costs the audio thread a block)
    {
        int n = 0;
        for (auto* s : chain) n += s->plugin->getLatencySamples();
        return n;
    }

    // Which interface inputs carry the guitar ([i]: mono, duplicated to stereo; [i, i+1]: a stereo pair) and which
    // output pair plays the monitor and the backing track.
    void setRoute (int i0, int i1, int o0) { const ScopedLock sl (lock); in0 = i0; in1 = i1; out0 = o0; }

    // Monitoring: off (exact silence), the guitar and the track, or the track only (a hardware amp monitors the guitar
    // itself). Unity: no gain stage between the rack and your ears.
    void setMonitor (bool on, bool guitar) { trackTarget = on ? 1.0f : 0.0f; guitarTarget = on && guitar ? 1.0f : 0.0f; }
    void setDeviceLatency (int samples) { deviceLatency = samples; } // the driver's input + output latency
    int trackDelay() const { return trackDelayNow; }

    void prepare (double r, int b)
    {
        const ScopedLock sl (lock);
        rate = r; block = b;
        work.setSize (jmax (2, work.getNumChannels()), b);
        trackBuf.setSize (2, b);
        for (auto* s : chain) prepareSlot (*s);
        transport.prepareToPlay (b, r);
        trackRing.clear();
        last = 0;
        gain = tgain = 0; // a reopened device starts silent: no first block ramping down from the old monitor gain
    }
    void release()
    {
        const ScopedLock sl (lock);
        for (auto* s : chain) s->plugin->releaseResources();
        transport.releaseResources();
    }

    void audioDeviceAboutToStart (AudioIODevice* d) override { prepare (d->getCurrentSampleRate(), d->getCurrentBufferSizeSamples()); }
    void audioDeviceStopped() override { release(); }
    void audioDeviceError (const String& message) override
    {
        MessageManager::callAsync ([message] { emit (object ({ { "event", "error" }, { "message", "device: " + message } })); });
    }

    void audioDeviceIOCallbackWithContext (const float* const* in, int numIn, float* const* outs, int numOut, int n,
                                           const AudioIODeviceCallbackContext&) override
    {
        const ScopedNoDenormals noDenormals; // the driver's thread may not flush them: a decaying tail would spike the CPU
        const auto t0 = Time::getHighResolutionTicks();
        const ScopedTryLock sl (lock);
        if (! sl.isLocked() || n > work.getNumSamples() || n > trackBuf.getNumSamples()) // a chain swap, or a block bigger than prepared: never allocate here
        {
            for (int c = 0; c < numOut; ++c) if (outs[c] != nullptr) FloatVectorOperations::clear (outs[c], n);
            return;
        }
        if (last) { const auto gap = Time::highResolutionTicksToSeconds (t0 - last) * 1000.0; gapMax = jmax (gapMax, gap); }
        last = t0;

        // The guitar: one input duplicated to stereo, or a stereo pair kept stereo, into the first plug-in.
        AudioBuffer<float> buf (work.getArrayOfWritePointers(), work.getNumChannels(), n);
        buf.clear();
        const auto* l = in0 >= 0 && in0 < numIn ? in[in0] : nullptr;
        const auto* r = in1 >= 0 && in1 < numIn ? in[in1] : l;
        if (l != nullptr) buf.copyFrom (0, 0, l, n);
        if (r != nullptr) buf.copyFrom (1, 0, r, n);
        inPeak = jmax (inPeak.load(), buf.getMagnitude (0, n));

        for (auto* s : chain) // PRE -> amp -> POST
        {
            auto& p = *s->plugin;
            AudioBuffer<float> view (work.getArrayOfWritePointers(), jmax (2, p.getTotalNumInputChannels(), p.getTotalNumOutputChannels()), n);
            if (s->bypass) p.processBlockBypassed (view, midi); else p.processBlock (view, midi);
            midi.clear();
            if (p.getTotalNumOutputChannels() == 1) buf.copyFrom (1, 0, buf, 0, 0, n); // a mono plug-in: both sides
        }
        // a plug-in's (or a float track file's) NaN or Inf never reaches the headphones (a float driver takes it raw) or
        // the call: jlimit lets NaN through
        const auto finite = [n] (AudioBuffer<float>& b)
        {
            for (int c = 0; c < 2; ++c)
                for (auto* x = b.getWritePointer (c), * e = x + n; x < e; ++x) *x = std::isfinite (*x) ? jlimit (-1.0f, 1.0f, *x) : 0.0f;
        };
        finite (buf);

        // The backing track, after the rack, at its own volume (transport.setGain); resampled to the device rate.
        AudioSourceChannelInfo info (&trackBuf, 0, n);
        transport.getNextAudioBlock (info);
        finite (trackBuf);

        // Hearing yourself: the guitar and the track on the chosen output pair, each ramped to its new gain over one
        // block (no clicks). Every other output is silent.
        const float g0 = gain, g1 = guitarTarget, h0 = tgain, h1 = trackTarget;
        for (int c = 0; c < numOut; ++c)
        {
            if (outs[c] == nullptr) continue;
            const int side = c - out0;
            if (side != 0 && side != 1) { FloatVectorOperations::clear (outs[c], n); continue; }
            const auto* g = buf.getReadPointer (side);
            const auto* t = trackBuf.getReadPointer (side);
            for (int i = 0; i < n; ++i)
            {
                const float f = (float) i / (float) n;
                outs[c][i] = jlimit (-1.0f, 1.0f, g[i] * (g0 + (g1 - g0) * f) + t[i] * (h0 + (h1 - h0) * f));
            }
            if (c < (int) outPeaks.size()) outPeaks[(size_t) c] = jmax (outPeaks[(size_t) c].load(), FloatVectorOperations::findMaximum (outs[c], n), -FloatVectorOperations::findMinimum (outs[c], n));
        }
        gain = g1; tgain = h1;

        // The call: guitar + track. You hear the track after the output latency, and what you play to it comes back
        // after the input latency and the plug-ins': the track waits that long here, so both reach friends as you played.
        int pl = 0;
        for (auto* s : chain) pl += s->plugin->getLatencySamples();
        const int d = jlimit (0, MAX_DELAY, deviceLatency.load() + pl);
        trackDelayNow = d;
        for (int c = 0; c < 2; ++c)
        {
            auto* ring = trackRing.getWritePointer (c);
            const auto* t = trackBuf.getReadPointer (c);
            auto* o = buf.getWritePointer (c);
            for (int i = 0; i < n; ++i)
            {
                ring[(tw + i) & TRACK_MASK] = t[i];
                o[i] = jlimit (-1.0f, 1.0f, o[i] + ring[(tw + i - d) & TRACK_MASK]);
            }
        }
        tw = (tw + n) & TRACK_MASK;
        outPeak = jmax (outPeak.load(), buf.getMagnitude (0, 0, n));
        push (buf, n);
        ++callbacks;
        const double ms = Time::highResolutionTicksToSeconds (Time::getHighResolutionTicks() - t0) * 1000.0;
        workMax = jmax (workMax, ms); workSum += ms;
    }

    // Stats since the last call, then reset.
    var take()
    {
        const int cb = callbacks.exchange (0);
        Array<var> peaks;
        for (auto& p : outPeaks) peaks.add (p.exchange (0));
        auto v = object ({ { "callbacks", cb }, { "gapMaxMs", gapMax }, { "processAvgMs", cb ? workSum / cb : 0.0 },
                           { "processMaxMs", workMax }, { "inPeak", inPeak.exchange (0) }, { "outPeak", outPeak.exchange (0) },
                           { "outPeaks", peaks }, { "feedDropped", dropped.exchange (0) } });
        gapMax = workSum = workMax = 0;
        return v;
    }

    // The null device: an internal clock calling the callback with 4 inputs (2 test tones, then outputs 1-2 back after
    // two blocks: its reported in + out latency) and 4 outputs. Catches up in bursts after each sleep (Windows sleeps
    // in ~1-16 ms steps); the call's 20 ms buffer evens that out.
    void startClock (double r, int b)
    {
        stopClock();
        prepare (r, b);
        clockRunning = true;
        clock = std::thread ([this, r, b]
        {
            AudioBuffer<float> ins (NULL_CH, b), io (NULL_CH, b), lag1 (2, b), lag2 (2, b);
            lag1.clear(); lag2.clear();
            double phase = 0;
            const auto start = Time::getMillisecondCounterHiRes();
            int64 done = 0;
            while (clockRunning)
            {
                const auto due = (int64) ((Time::getMillisecondCounterHiRes() - start) * r / 1000.0);
                for (int k = 0; done + b <= due && k < 100; ++k, done += b)
                {
                    for (int c = 0; c < 2; ++c)
                    {
                        for (int i = 0; i < b; ++i) ins.setSample (c, i, 0.05f * (float) std::sin ((phase + i) * MathConstants<double>::twoPi * 110.0 * (c + 1) / r));
                        ins.copyFrom (c + 2, 0, lag2, c, 0, b);
                    }
                    phase = std::fmod (phase + b, r); // every tone is a whole number of Hz: periodic over 1 s
                    io.clear();
                    audioDeviceIOCallbackWithContext (ins.getArrayOfReadPointers(), NULL_CH, io.getArrayOfWritePointers(), NULL_CH, b, {});
                    std::swap (lag1, lag2);
                    for (int c = 0; c < 2; ++c) lag1.copyFrom (c, 0, io, c, 0, b);
                }
                if (done + b <= due) done = due; // fell more than 100 blocks behind (a stalled machine): skip ahead
                Thread::sleep (1);
            }
            release();
        });
    }
    void stopClock() { clockRunning = false; if (clock.joinable()) clock.join(); }

    static constexpr int NULL_CH = 4;
    AudioTransportSource transport; // the backing track (App sets its source)
    // reads the track file ahead of the audio thread. High priority: it decodes each chunk under a lock the audio thread
    // also takes (BufferingAudioSource), so it must not be preempted holding it.
    // shortcut: a slow disk read under that lock still stalls one callback; a lock-free reader if dropouts show with a track
    TimeSliceThread readAhead { "pf-track" };

private:
    // RT side of the feed: stereo float into a lock-free FIFO; the feed thread converts and writes stdout.
    void push (const AudioBuffer<float>& buf, int n)
    {
        int s1, n1, s2, n2;
        if (fifo.getFreeSpace() < n) { dropped += n; return; } // Electron isn't reading: drop, never block
        fifo.prepareToWrite (n, s1, n1, s2, n2);
        for (int i = 0; i < n1; ++i) { ring[2 * (s1 + i)] = buf.getSample (0, i); ring[2 * (s1 + i) + 1] = buf.getSample (1, i); }
        for (int i = 0; i < n2; ++i) { ring[2 * (s2 + i)] = buf.getSample (0, n1 + i); ring[2 * (s2 + i) + 1] = buf.getSample (1, n1 + i); }
        fifo.finishedWrite (n1 + n2);
    }

    void run() override
    {
        std::vector<int16_t> pcm (2 * CHUNK);
        while (! threadShouldExit())
        {
            if (fifo.getNumReady() < CHUNK) { wait (1); continue; }
            int s1, n1, s2, n2;
            fifo.prepareToRead (CHUNK, s1, n1, s2, n2);
            auto conv = [] (float v) { return (int16_t) jlimit (-32768.0f, 32767.0f, v * 32768.0f); };
            for (int i = 0; i < 2 * n1; ++i) pcm[(size_t) i] = conv (ring[(size_t) (2 * s1 + i)]);
            for (int i = 0; i < 2 * n2; ++i) pcm[(size_t) (2 * n1 + i)] = conv (ring[(size_t) (2 * s2 + i)]);
            fifo.finishedRead (n1 + n2);
            if (std::fwrite (pcm.data(), 2, pcm.size(), out) != pcm.size() || std::fflush (out) != 0)
            {
                MessageManager::callAsync ([] { JUCEApplication::quit(); }); // Electron is gone
                return;
            }
        }
    }

    static constexpr int CHUNK = 480; // 10 ms at 48 kHz, as loopback-capture sends for Add app
    static constexpr int RING = 48000; // 1 s of stereo frames
    FILE* out;
    AbstractFifo fifo { RING };
    std::vector<float> ring = std::vector<float> (2 * RING);
    std::atomic<int> dropped { 0 };

    CriticalSection lock;
    std::vector<Slot*> chain;
    int in0 = 0, in1 = -1, out0 = 0;
    std::atomic<bool> clockRunning { false };
    std::atomic<float> guitarTarget { 0 }, trackTarget { 0 };
    float gain = 0, tgain = 0;
    // the track's delay line for the call: up to 200 ms
    static constexpr int MAX_DELAY = 9600, TRACK_MASK = 16383;
    AudioBuffer<float> trackRing { 2, TRACK_MASK + 1 };
    int tw = 0;
    std::atomic<int> deviceLatency { 0 }, trackDelayNow { 0 };
    std::thread clock;
    AudioBuffer<float> work { 2, 64 }, trackBuf { 2, 64 };
    MidiBuffer midi;
    double rate = 48000;
    int block = 0;
    int64 last = 0;
    std::atomic<int> callbacks { 0 };
    double gapMax = 0, workSum = 0, workMax = 0;
    std::atomic<float> inPeak { 0 }, outPeak { 0 };
    std::array<std::atomic<float>, 16> outPeaks {};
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

private:
    std::function<void()> closed;
};

class App final : public JUCEApplication, private Timer, private ChangeListener
{
public:
    const String getApplicationName() override { return "pf-host"; }
    const String getApplicationVersion() override { return "0.3.0"; }
    bool moreThanOneInstanceAllowed() override { return true; }

    void initialise (const String&) override
    {
        auto* out = privateStdout();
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
        trackFormats.registerBasicFormats();
        devices.addChangeListener (this);
        const auto plugin = findPlugin();
        emit (object ({ { "event", "ready" }, { "version", getApplicationVersion() },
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
        closeDevice();
        editors.clear();
        engine->setChain ({});
        engine->transport.setSource (nullptr);
        trackBuffer = nullptr; trackSource = nullptr; // before the engine's read-ahead thread they're registered with
        engine = nullptr; // stops the feed thread
        amp = nullptr; pre.clear(); post.clear(); // the plug-ins, after the engine stopped using them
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
        if (cmd == "close") { closeDevice(); return reply (object ({})); }
        if (cmd == "load")
        {
            const auto f = msg["path"].isString() ? File (msg["path"].toString()) : findPlugin();
            if (! f.exists()) return emit (object ({ { "id", id }, { "ok", false }, { "missing", true }, { "error", "TONE3000 plug-in not installed" } }));
            String err;
            auto s = make (f.getFullPathName(), {}, err);
            if (s == nullptr) return refuse (err);
            s->id = 0;
            editors.erase (0); // belongs to the old plug-in
            std::swap (amp, s);
            rebuild();
            s = nullptr; // the old one, after the swap
            return reply (slotInfo (*amp));
        }
        if (cmd == "amp")
        {
            // an amp off the chain missed every device reopen: prepare it for the current buffer before it plays again
            if (amp && ! ampOn && (bool) msg["on"]) engine->prepareSlot (*amp);
            ampOn = (bool) msg["on"];
            rebuild();
            return reply (object ({ { "latencySamples", engine->latencySamples() } }));
        }
        if (cmd == "add")
        {
            auto* side = msg["side"] == var ("pre") ? &pre : msg["side"] == var ("post") ? &post : nullptr;
            if (side == nullptr) return refuse ("side must be pre or post");
            if (side->size() >= 6) return refuse ("6 effects per side at most");
            String err;
            auto s = make (msg["file"].toString(), msg["uid"].toString(), err);
            if (s == nullptr) return refuse (err);
            s->id = ++lastId;
            auto& info = *s;
            side->insert (side->begin() + jlimit (0, (int) side->size(), (int) msg["index"]), std::move (s));
            rebuild();
            return reply (slotInfo (info));
        }
        if (cmd == "remove" || cmd == "move" || cmd == "bypass")
        {
            auto* list = &pre;
            auto it = find ((int) msg["slot"], list);
            if (it == list->end()) return refuse ("no such effect");
            if (cmd == "bypass") { (*it)->bypass = (bool) msg["on"]; return reply (object ({})); }
            const auto at = it - list->begin();
            auto s = std::move (*it);
            list->erase (it);
            if (cmd == "move")
            {
                auto* to = msg["side"] == var ("post") ? &post : &pre;
                if (to->size() >= 6) { list->insert (list->begin() + at, std::move (s)); return refuse ("6 effects per side at most"); }
                to->insert (to->begin() + jlimit (0, (int) to->size(), (int) msg["index"]), std::move (s));
                rebuild();
                return reply (rack());
            }
            editors.erase (s->id);
            rebuild();
            s->plugin->releaseResources(); // off the audio thread, after it stopped using it
            s = nullptr;
            return reply (rack());
        }
        if (cmd == "rack") return reply (rack());
        if (cmd == "editor" && ! msg["show"] && msg["slot"].isVoid()) { for (auto& [k, w] : editors) w->setVisible (false); return reply (object ({})); } // all
        if (cmd == "editor") { const auto err = showEditor ((int) msg["slot"], (bool) msg["show"]); return err.isEmpty() ? reply (object ({})) : refuse (err); }
        if (cmd == "monitor") { engine->setMonitor ((bool) msg["on"], ! msg.hasProperty ("guitar") || (bool) msg["guitar"]); return reply (object ({})); }
        if (cmd == "getState" || cmd == "setState")
        {
            auto* s = slot ((int) msg["slot"]);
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
        if (cmd == "track") { const auto err = track (msg); return err.isEmpty() ? reply (trackInfo()) : refuse (err); }
        if (cmd == "stats") return reply (stats());
        if (cmd == "quit") { reply (object ({})); return quit(); }
        refuse ("unknown command: " + cmd);
    }

private:
    using Slots = std::vector<std::unique_ptr<Slot>>;

    // ---------- the rack
    // A plug-in from a file (and, for effects, the scanned uid main.js checked), prepared for the running device.
    std::unique_ptr<Slot> make (const String& file, const String& uid, String& err)
    {
        OwnedArray<PluginDescription> found;
        for (auto* fmt : formats.getFormats()) if (fmt->fileMightContainThisPluginType (file)) fmt->findAllTypesForFile (found, file);
        PluginDescription* d = nullptr;
        for (auto* f : found) if (uid.isEmpty() || f->createIdentifierString() == uid) { d = f; break; }
        if (d == nullptr) { err = "no plug-in in " + file; return nullptr; }
        auto p = formats.createPluginInstance (*d, 48000.0, 64, err);
        if (! p) { err = "the plug-in failed to load: " + err; return nullptr; }
        auto s = std::make_unique<Slot>();
        s->uid = d->createIdentifierString();
        s->name = d->name;
        s->plugin = std::move (p);
        engine->prepareSlot (*s);
        return s;
    }

    // The chain the audio thread runs: PRE, the amp (if on and loaded), POST.
    void rebuild()
    {
        std::vector<Slot*> c;
        for (auto& s : pre) c.push_back (s.get());
        if (amp && ampOn) c.push_back (amp.get());
        for (auto& s : post) c.push_back (s.get());
        engine->setChain (std::move (c));
    }

    Slots::iterator find (int id, Slots*& list)
    {
        for (auto* l : { &pre, &post })
            for (auto it = l->begin(); it != l->end(); ++it)
                if ((*it)->id == id) { list = l; return it; }
        list = &pre;
        return pre.end();
    }
    Slot* slot (int id)
    {
        if (id == 0) return amp.get();
        Slots* l;
        auto it = find (id, l);
        return it == l->end() ? nullptr : it->get();
    }

    var slotInfo (Slot& s)
    {
        return object ({ { "slot", s.id }, { "uid", s.uid }, { "name", s.name }, { "latencySamples", s.plugin->getLatencySamples() },
                         { "bypass", s.bypass.load() }, { "hasEditor", s.plugin->hasEditor() } });
    }
    var rack()
    {
        Array<var> a, b;
        for (auto& s : pre) a.add (slotInfo (*s));
        for (auto& s : post) b.add (slotInfo (*s));
        return object ({ { "pre", a }, { "post", b }, { "amp", amp ? slotInfo (*amp) : var() }, { "ampOn", ampOn },
                         { "latencySamples", engine->latencySamples() } });
    }

    String showEditor (int id, bool show)
    {
        auto it = editors.find (id);
        if (! show) { if (it != editors.end()) it->second->setVisible (false); return {}; }
        auto* s = slot (id);
        if (s == nullptr) return id == 0 ? "no plug-in loaded" : "no such effect";
        if (it == editors.end())
        {
            if (! s->plugin->hasEditor()) return "this plug-in has no window";
            auto* e = s->plugin->createEditorAndMakeActive();
            if (e == nullptr) return "the plug-in's window failed to open";
            it = editors.emplace (id, std::make_unique<EditorWindow> (s->name, e, [id] { emit (object ({ { "event", "editor" }, { "slot", id }, { "visible", false } })); })).first;
        }
        it->second->setVisible (true);
#if JUCE_MAC
        Process::makeForegroundProcess(); // the click was in Ping Floyd: bring the window in front of it
#endif
        it->second->toFront (true);
        return {};
    }

    // ---------- the backing track
    String track (const var& msg)
    {
        auto& t = engine->transport;
        if (msg["unload"]) { t.stop(); t.setSource (nullptr); trackBuffer = nullptr; trackSource = nullptr; trackName = {}; return {}; }
        if (msg["load"].isString())
        {
            const File f (msg["load"].toString());
            auto* reader = trackFormats.createReaderFor (f);
            if (reader == nullptr) return "can't read " + f.getFileName() + " (WAV, AIFF, FLAC, Ogg or MP3)";
            auto src = std::make_unique<AudioFormatReaderSource> (reader, true);
            src->setLooping (trackSource && trackSource->isLooping());
            t.stop();
            auto buffer = std::make_unique<BufferingAudioSource> (src.get(), engine->readAhead, false, 96000, 2);
            t.setSource (buffer.get(), 0, nullptr, reader->sampleRate, 2); // resampled to the device's 48 kHz
            trackBuffer = std::move (buffer); // the old ones, after the transport let go of them
            trackSource = std::move (src);
            trackName = f.getFileName();
        }
        if (trackSource == nullptr) return "no track loaded";
        if (msg.hasProperty ("loop")) trackSource->setLooping ((bool) msg["loop"]);
        if (msg.hasProperty ("volume")) t.setGain (jlimit (0.0f, 1.0f, (float) msg["volume"]));
        if (msg.hasProperty ("seek")) t.setPosition (jlimit (0.0, t.getLengthInSeconds(), (double) msg["seek"]));
        if (msg.hasProperty ("play"))
        {
            if (! (bool) msg["play"]) t.stop();
            else
            {
                if (t.hasStreamFinished()) t.setPosition (0);
                AudioBuffer<float> probe (2, 8192); // the read-ahead holds the start: playing earlier inserts silence (the track would slip)
                trackBuffer->waitForNextAudioBlockReady (AudioSourceChannelInfo (probe), 2000);
                t.start();
            }
        }
        return {};
    }
    var trackInfo()
    {
        auto& t = engine->transport;
        if (trackSource == nullptr) return object ({ { "loaded", false } });
        return object ({ { "loaded", true }, { "name", trackName }, { "pos", t.getCurrentPosition() }, { "dur", t.getLengthInSeconds() },
                         { "playing", t.isPlaying() }, { "loop", trackSource->isLooping() }, { "volume", t.getGain() },
                         { "syncMs", engine->trackDelay() / 48.0 } });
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
            engine->setDeviceLatency (2 * buffer);
            engine->startClock (rate, buffer);
            nullOpen = true; nullBuffer = buffer;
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
            engine->setDeviceLatency (d->getInputLatencyInSamples() + d->getOutputLatencyInSamples());
            devices.addAudioCallback (engine.get());
        }
        startTimer (250);
        return {};
    }

    String route (const var& msg)
    {
        const auto* ins = msg["inputs"].getArray();
        const auto* outs = msg["outputs"].getArray();
        const int i0 = ins && ins->size() > 0 ? (int) (*ins)[0] : 0, i1 = ins && ins->size() > 1 ? (int) (*ins)[1] : -1;
        const int o0 = outs && outs->size() > 0 ? (int) (*outs)[0] : 0;
        if (i0 < 0 || i0 > 63 || i1 < -1 || i1 > 63 || o0 < 0 || o0 > 63) return "no such channel";
        engine->setRoute (i0, i1, o0);
        return {};
    }

    void closeDevice()
    {
        stopTimer();
        engine->stopClock();
        engine->setMonitor (false, false); // a reopened device starts silent: the app turns it on again
        engine->transport.stop();
        nullOpen = false;
        devices.removeAudioCallback (engine.get());
        devices.closeAudioDevice();
    }

    var deviceInfo()
    {
        Array<var> sizes, ins, outs;
        if (nullOpen)
        {
            for (int c = 1; c <= Engine::NULL_CH; ++c) { ins.add (c <= 2 ? "Test tone " + String (c) : "Loopback " + String (c - 2)); outs.add ("Out " + String (c)); }
            return object ({ { "type", "null" }, { "name", "Null (test tone)" }, { "rate", 48000 }, { "buffer", nullBuffer }, { "inLatency", nullBuffer }, { "outLatency", nullBuffer },
                             { "bufferSizes", Array<var> { 64, 128, 256 } }, { "inputNames", ins }, { "outputNames", outs },
                             { "roundTripMs", latencyMs() } });
        }
        auto* d = devices.getCurrentAudioDevice();
        if (d == nullptr) return object ({});
        for (auto s : d->getAvailableBufferSizes()) sizes.add (s);
        for (auto& n : d->getInputChannelNames()) ins.add (n);
        for (auto& n : d->getOutputChannelNames()) outs.add (n);
        return object ({ { "type", d->getTypeName() }, { "name", d->getName() }, { "rate", d->getCurrentSampleRate() },
                         { "buffer", d->getCurrentBufferSizeSamples() }, { "bufferSizes", sizes }, { "inputNames", ins }, { "outputNames", outs },
                         { "inLatency", d->getInputLatencyInSamples() }, { "outLatency", d->getOutputLatencyInSamples() },
                         { "roundTripMs", latencyMs() } });
    }

    // What the driver reports for in + out plus every plug-in's own latency (not a cable measurement).
    double latencyMs()
    {
        const int pl = engine->latencySamples();
        if (nullOpen) return (2 * nullBuffer + pl) * 1000.0 / 48000.0;
        auto* d = devices.getCurrentAudioDevice();
        return d ? (d->getInputLatencyInSamples() + d->getOutputLatencyInSamples() + pl) * 1000.0 / d->getCurrentSampleRate() : 0.0;
    }

    var stats()
    {
        auto v = engine->take();
        auto* o = v.getDynamicObject();
        auto* d = devices.getCurrentAudioDevice();
        o->setProperty ("open", nullOpen || d != nullptr);
        o->setProperty ("roundTripMs", latencyMs());
        o->setProperty ("pluginLatencySamples", engine->latencySamples());
        o->setProperty ("trackDelaySamples", engine->trackDelay());
        o->setProperty ("buffer", nullOpen ? nullBuffer : d ? d->getCurrentBufferSizeSamples() : 0);
        o->setProperty ("dropouts", nullOpen ? 0 : devices.getXRunCount()); // since the device opened
        o->setProperty ("cpu", nullOpen ? 0.0 : devices.getCpuUsage());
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
        types.add (object ({ { "type", "null" }, { "inputs", Array<var> { "Null (test tone)" } }, { "outputs", Array<var> { "Null (test tone)" } } }));
        return types;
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
            for (auto* d : found)
                if (! d->isInstrument && (d->numInputChannels > 0 || d->category.startsWith ("Fx"))) // effects (some report no buses until loaded)
                    line (object ({ { "plugin", object ({ { "name", d->name }, { "vendor", d->manufacturerName }, { "category", d->category },
                                                          { "file", d->fileOrIdentifier }, { "uid", d->createIdentifierString() } }) } }));
        }
        line (object ({ { "done", true } }));
    }

    void timerCallback() override
    {
        if (trackSource) { auto v = trackInfo(); v.getDynamicObject()->setProperty ("event", "track"); emit (v); } // 4x a second
        if (++ticks % 4) return;
        auto v = stats();
        v.getDynamicObject()->setProperty ("event", "stats");
        emit (v);
    }

    // The interface was unplugged or its driver stopped: say so (the app shows it and may reopen).
    void changeListenerCallback (ChangeBroadcaster*) override
    {
        if (isTimerRunning() && ! nullOpen && devices.getCurrentAudioDevice() == nullptr)
        {
            stopTimer();
            emit (object ({ { "event", "closed" } }));
        }
    }

    AudioPluginFormatManager formats;
    AudioFormatManager trackFormats;
    AudioDeviceManager devices;
    std::unique_ptr<Engine> engine;
    std::unique_ptr<Slot> amp; // slot 0
    Slots pre, post;
    bool ampOn = true;
    int lastId = 0, ticks = 0;
    std::map<int, std::unique_ptr<EditorWindow>> editors;
    std::unique_ptr<AudioFormatReaderSource> trackSource;
    std::unique_ptr<BufferingAudioSource> trackBuffer;
    String trackName;
    bool nullOpen = false;
    int nullBuffer = 64;
};

START_JUCE_APPLICATION (App)
