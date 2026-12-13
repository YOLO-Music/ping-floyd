// pf-host: Ping Floyd's native guitar engine, a helper process that Electron's main.js runs (desktop only).
// It opens an audio interface (ASIO on Windows, CoreAudio on macOS), runs the guitar input through a hosted VST3 (on
// macOS also AU) plug-in (TONE3000's, which the user installs) in the driver callback, plays the result on the
// interface's outputs when monitoring is on (hearing yourself at the driver's latency), and sends the same stereo
// to the call.
//
// Protocol (one JSON object per line):
//   stdin   commands  {"id": 1, "cmd": "open", ...}; closing stdin quits cleanly
//   stderr  replies   {"id": 1, "ok": true, ...} / {"id": 1, "ok": false, "error": "..."}
//           events    {"event": "ready" | "stats" | "editor" | "closed" | "error", ...}
//   stdout  PCM only: the processed stereo, 16-bit 48 kHz interleaved, 10 ms chunks (renderer/app-audio.js's format)
// Commands: list; open {type, device, output?, rate, buffer, inputs: [0] | [1] | [0, 1], tone?}; close;
//   load {path?}; editor {show}; monitor {on}; getState; setState {state}; stats; quit.
// Device type "null" has no audio I/O: an internal clock and a quiet 110 Hz test tone as the input (tests, CI).
// Licence: AGPLv3 (see ../LICENSE.md): JUCE under its AGPLv3 option, the ASIO SDK under GPLv3.
#define _CRT_SECURE_NO_WARNINGS // _open for NUL below
#include <JuceHeader.h>
#include <cstdio>
#include <iostream>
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

// Where TONE3000's installer puts the plug-in (system-wide or per user): the VST3, else (macOS) the AU.
static File findPlugin()
{
    StringArray paths;
#if JUCE_WINDOWS
    paths.add (SystemStats::getEnvironmentVariable ("CommonProgramFiles", "C:\\Program Files\\Common Files") + "\\VST3\\TONE3000.vst3");
    paths.add (SystemStats::getEnvironmentVariable ("LOCALAPPDATA", {}) + "\\Programs\\Common\\VST3\\TONE3000.vst3");
#elif JUCE_MAC
    for (auto* p : { "/Library/Audio/Plug-Ins/VST3/TONE3000.vst3", "~/Library/Audio/Plug-Ins/VST3/TONE3000.vst3",
                     "/Library/Audio/Plug-Ins/Components/TONE3000.component", "~/Library/Audio/Plug-Ins/Components/TONE3000.component" })
        paths.add (String (p).replace ("~", File::getSpecialLocation (File::userHomeDirectory).getFullPathName()));
#endif
    for (auto& p : paths)
        if (File::isAbsolutePath (p) && File (p).exists()) // LOCALAPPDATA may be unset
            return File (p);
    return {};
}

class Engine final : public AudioIODeviceCallback, private Thread
{
public:
    explicit Engine (FILE* pcmOut) : Thread ("pf-feed"), out (pcmOut) { startThread (Thread::Priority::high); }
    ~Engine() override { stopClock(); stopThread (2000); }

    // Swaps the plug-in (message thread). The audio thread skips blocks while the lock is held.
    std::unique_ptr<AudioPluginInstance> setPlugin (std::unique_ptr<AudioPluginInstance> p)
    {
        const ScopedLock sl (lock);
        std::swap (plugin, p);
        if (block > 0) prepareLocked();
        return p; // the old one, deleted by the caller outside the lock
    }
    AudioPluginInstance* getPlugin() const { return plugin.get(); }

    void setMonitor (bool on) { monitorGain = on ? 1.0f : 0.0f; } // unity: no gain stage between the plug-in and your ears
    void setTone (bool on) { tone = on; }

    void prepare (double r, int b) { const ScopedLock sl (lock); rate = r; block = b; prepareLocked(); }
    void prepareLocked()
    {
        const int ch = jmax (2, plugin ? jmax (plugin->getTotalNumInputChannels(), plugin->getTotalNumOutputChannels()) : 2);
        work.setSize (ch, block);
        if (plugin) { plugin->setRateAndBufferSizeDetails (rate, block); plugin->prepareToPlay (rate, block); }
        last = 0;
        gain = 0; // a reopened device starts silent: no first block ramping down from the old monitor gain
    }

    void audioDeviceAboutToStart (AudioIODevice* d) override { prepare (d->getCurrentSampleRate(), d->getCurrentBufferSizeSamples()); }
    void audioDeviceStopped() override { const ScopedLock sl (lock); if (plugin) plugin->releaseResources(); }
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
        if (! sl.isLocked() || n > work.getNumSamples()) // a plug-in swap, or a block bigger than prepared: never allocate here
        {
            for (int c = 0; c < numOut; ++c) if (outs[c] != nullptr) FloatVectorOperations::clear (outs[c], n);
            return;
        }
        if (last) { const auto gap = Time::highResolutionTicksToSeconds (t0 - last) * 1000.0; gapMax = jmax (gapMax, gap); }
        last = t0;

        // The guitar: every active input summed to mono at full level (In 1 + 2 centred, like rtc.pick), into each plug-in input.
        AudioBuffer<float> buf (work.getArrayOfWritePointers(), work.getNumChannels(), n);
        auto* mono = buf.getWritePointer (0);
        if (tone)
        {
            for (int i = 0; i < n; ++i) mono[i] = 0.05f * (float) std::sin (phase + i * MathConstants<double>::twoPi * 110.0 / rate);
            phase = std::fmod (phase + n * MathConstants<double>::twoPi * 110.0 / rate, MathConstants<double>::twoPi);
        }
        else
        {
            FloatVectorOperations::clear (mono, n);
            for (int c = 0; c < numIn; ++c) if (in[c] != nullptr) FloatVectorOperations::add (mono, in[c], n);
        }
        inPeak = jmax (inPeak.load(), FloatVectorOperations::findMaximum (mono, n), -FloatVectorOperations::findMinimum (mono, n));
        for (int c = 1; c < buf.getNumChannels(); ++c) buf.copyFrom (c, 0, mono, n);
        if (plugin) plugin->processBlock (buf, midi);
        midi.clear();
        for (int c = 0; c < buf.getNumChannels(); ++c) // a plug-in's NaN or Inf never reaches the headphones (a float driver takes it raw) or the call
            for (auto* s = buf.getWritePointer (c), * e = s + n; s < e; ++s) *s = std::isfinite (*s) ? jlimit (-1.0f, 1.0f, *s) : 0.0f;

        // Hearing yourself: the plug-in's stereo on outputs 1-2, ramped to the new gain over one block (no clicks).
        const float g0 = gain, g1 = monitorGain;
        const int right = buf.getNumChannels() > 1 ? 1 : 0;
        for (int c = 0; c < numOut; ++c)
        {
            if (outs[c] == nullptr) continue;
            if (c > 1 || (g0 == 0.0f && g1 == 0.0f)) { FloatVectorOperations::clear (outs[c], n); continue; }
            const auto* src = buf.getReadPointer (c == 0 ? 0 : right);
            for (int i = 0; i < n; ++i) outs[c][i] = src[i] * (g0 + (g1 - g0) * (float) i / (float) n);
        }
        gain = g1;
        outPeak = jmax (outPeak.load(), buf.getMagnitude (0, 0, n));
        push (buf, n, right);
        ++callbacks;
        const double ms = Time::highResolutionTicksToSeconds (Time::getHighResolutionTicks() - t0) * 1000.0;
        workMax = jmax (workMax, ms); workSum += ms;
    }

    // Stats since the last call, then reset.
    var take()
    {
        const int cb = callbacks.exchange (0);
        auto v = object ({ { "callbacks", cb }, { "gapMaxMs", gapMax }, { "processAvgMs", cb ? workSum / cb : 0.0 },
                           { "processMaxMs", workMax }, { "inPeak", inPeak.exchange (0) }, { "outPeak", outPeak.exchange (0) },
                           { "feedDropped", dropped.exchange (0) } });
        gapMax = workSum = workMax = 0;
        return v;
    }

    // The null device: an internal clock calling the callback with the test tone. Catches up in bursts after
    // each sleep (Windows sleeps in ~1-16 ms steps); the call's 20 ms buffer evens that out.
    void startClock (double r, int b)
    {
        stopClock();
        prepare (r, b);
        clockRunning = true;
        clock = std::thread ([this, r, b]
        {
            AudioBuffer<float> io (2, b);
            const auto start = Time::getMillisecondCounterHiRes();
            int64 done = 0;
            while (clockRunning)
            {
                const auto due = (int64) ((Time::getMillisecondCounterHiRes() - start) * r / 1000.0);
                for (int k = 0; done + b <= due && k < 100; ++k, done += b)
                {
                    io.clear();
                    audioDeviceIOCallbackWithContext (io.getArrayOfReadPointers(), 2, io.getArrayOfWritePointers(), 2, b, {});
                }
                if (done + b <= due) done = due; // fell more than 100 blocks behind (a stalled machine): skip ahead
                Thread::sleep (1);
            }
            const ScopedLock sl (lock);
            if (plugin) plugin->releaseResources();
        });
    }
    void stopClock() { clockRunning = false; if (clock.joinable()) clock.join(); }

private:
    // RT side of the feed: stereo float into a lock-free FIFO; the feed thread converts and writes stdout.
    void push (const AudioBuffer<float>& buf, int n, int right)
    {
        int s1, n1, s2, n2;
        if (fifo.getFreeSpace() < n) { dropped += n; return; } // Electron isn't reading: drop, never block
        fifo.prepareToWrite (n, s1, n1, s2, n2);
        for (int i = 0; i < n1; ++i) { ring[2 * (s1 + i)] = buf.getSample (0, i); ring[2 * (s1 + i) + 1] = buf.getSample (right, i); }
        for (int i = 0; i < n2; ++i) { ring[2 * (s2 + i)] = buf.getSample (0, n1 + i); ring[2 * (s2 + i) + 1] = buf.getSample (right, n1 + i); }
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
    std::unique_ptr<AudioPluginInstance> plugin;
    std::atomic<bool> tone { false }, clockRunning { false };
    std::atomic<float> monitorGain { 0 };
    float gain = 0;
    std::thread clock;
    AudioBuffer<float> work;
    MidiBuffer midi;
    double rate = 48000, phase = 0;
    int block = 0;
    int64 last = 0;
    std::atomic<int> callbacks { 0 };
    double gapMax = 0, workSum = 0, workMax = 0;
    std::atomic<float> inPeak { 0 }, outPeak { 0 };
};

class EditorWindow final : public DocumentWindow
{
public:
    EditorWindow (AudioProcessorEditor* e, std::function<void()> onClose)
        : DocumentWindow ("TONE3000 - Ping Floyd", Colours::black, DocumentWindow::closeButton | DocumentWindow::minimiseButton),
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
    const String getApplicationVersion() override { return "0.2.0"; }
    bool moreThanOneInstanceAllowed() override { return true; }

    void initialise (const String&) override
    {
        // stdout carries PCM only: keep a private copy of it and point fd 1 at the null device, so a plug-in that
        // prints can't corrupt the audio.
        const int pcm = pf_dup (1);
#if JUCE_WINDOWS
        _setmode (pcm, _O_BINARY);
        const int nul = _open ("NUL", _O_WRONLY);
#else
        const int nul = ::open ("/dev/null", O_WRONLY); // App::open is the device command
#endif
        if (nul >= 0) pf_dup2 (nul, 1);
        engine = std::make_unique<Engine> (pf_fdopen (pcm, "wb"));
#if JUCE_MAC
        Process::setDockIconVisible (false); // an accessory: no Dock icon or menu bar, but its editor window can take the keyboard
#endif

        addDefaultFormatsToManager (formats);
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
        stopTimer();
        closeDevice();
        editor = nullptr;
        engine = nullptr; // stops the feed thread, deletes the plug-in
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
        if (cmd == "close") { closeDevice(); return reply (object ({})); }
        if (cmd == "load")
        {
            const auto f = msg["path"].isString() ? File (msg["path"].toString()) : findPlugin();
            if (! f.exists()) return emit (object ({ { "id", id }, { "ok", false }, { "missing", true }, { "error", "TONE3000 plug-in not installed" } }));
            const auto err = load (f);
            return err.isEmpty() ? reply (pluginInfo (f)) : refuse (err);
        }
        if (cmd == "editor") { const auto err = showEditor ((bool) msg["show"]); return err.isEmpty() ? reply (object ({ { "visible", editor && editor->isVisible() } })) : refuse (err); }
        if (cmd == "monitor")
        {
            engine->setMonitor ((bool) msg["on"]);
            return reply (object ({}));
        }
        if (cmd == "getState" || cmd == "setState")
        {
            auto* p = engine->getPlugin();
            if (p == nullptr) return refuse ("no plug-in loaded");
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
        if (cmd == "stats") return reply (stats());
        if (cmd == "quit") { reply (object ({})); return quit(); }
        refuse ("unknown command: " + cmd);
    }

private:
    String open (const var& msg)
    {
        closeDevice();
        const auto type = msg["type"].toString();
        const double rate = msg.hasProperty ("rate") ? (double) msg["rate"] : 48000.0;
        const int buffer = msg.hasProperty ("buffer") ? (int) msg["buffer"] : 64;
        if (rate != 48000.0) return "only 48000 Hz is supported (the call runs at 48 kHz)";
        if (buffer < 16 || buffer > 4096) return "buffer must be 16-4096 frames";
        engine->setTone (type == "null" || (bool) msg["tone"]);
        if (type == "null")
        {
            engine->startClock (rate, buffer);
            nullOpen = true; nullBuffer = buffer;
            startTimer (1000);
            return {};
        }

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
        setup.inputChannels.clear();
        if (auto* ins = msg["inputs"].getArray(); ins != nullptr && ! ins->isEmpty())
            for (auto& c : *ins) setup.inputChannels.setBit (jlimit (0, 63, (int) c));
        else
            setup.inputChannels.setBit (0);
        setup.outputChannels.clear(); setup.outputChannels.setRange (0, 2, true);
        if (auto err = devices.setAudioDeviceSetup (setup, true); err.isNotEmpty()) return err;
        auto* d = devices.getCurrentAudioDevice();
        if (d == nullptr) return "no device open";
        if (d->getCurrentSampleRate() != 48000.0) { const auto r = d->getCurrentSampleRate(); devices.closeAudioDevice(); return "the device runs at " + String (r) + " Hz, not 48000"; }
        devices.addAudioCallback (engine.get());
        startTimer (1000);
        return {};
    }

    void closeDevice()
    {
        stopTimer();
        engine->stopClock();
        engine->setMonitor (false); // a reopened device starts silent: the app turns it on again
        nullOpen = false;
        devices.removeAudioCallback (engine.get());
        devices.closeAudioDevice();
    }

    var deviceInfo()
    {
        if (nullOpen)
            return object ({ { "type", "null" }, { "name", "Null (test tone)" }, { "rate", 48000 }, { "buffer", nullBuffer },
                             { "bufferSizes", Array<var> { 64, 128, 256 } }, { "inputNames", Array<var> { "Test tone" } },
                             { "roundTripMs", latencyMs() } });
        auto* d = devices.getCurrentAudioDevice();
        if (d == nullptr) return object ({});
        Array<var> sizes, ins;
        for (auto s : d->getAvailableBufferSizes()) sizes.add (s);
        for (auto& n : d->getInputChannelNames()) ins.add (n);
        return object ({ { "type", d->getTypeName() }, { "name", d->getName() }, { "rate", d->getCurrentSampleRate() },
                         { "buffer", d->getCurrentBufferSizeSamples() }, { "bufferSizes", sizes }, { "inputNames", ins },
                         { "inLatency", d->getInputLatencyInSamples() }, { "outLatency", d->getOutputLatencyInSamples() },
                         { "roundTripMs", latencyMs() } });
    }

    // What the driver reports for in + out plus the plug-in's own latency (not a cable measurement).
    double latencyMs()
    {
        const int pl = engine->getPlugin() ? engine->getPlugin()->getLatencySamples() : 0;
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
        o->setProperty ("buffer", nullOpen ? nullBuffer : d ? d->getCurrentBufferSizeSamples() : 0);
        o->setProperty ("dropouts", nullOpen ? 0 : devices.getXRunCount()); // since the device opened
        o->setProperty ("cpu", nullOpen ? 0.0 : devices.getCpuUsage());
        return v;
    }

    String load (const File& f)
    {
        OwnedArray<PluginDescription> found;
        for (auto* fmt : formats.getFormats()) fmt->findAllTypesForFile (found, f.getFullPathName());
        if (found.isEmpty()) return "no plug-in in " + f.getFullPathName();
        String error;
        auto p = formats.createPluginInstance (*found[0], 48000.0, 64, error);
        if (! p) return "the plug-in failed to load: " + error;
        p->enableAllBuses();
        desc = *found[0];
        editor = nullptr; // belongs to the old plug-in
        engine->setPlugin (std::move (p)); // the old one is deleted here, after the swap
        return {};
    }

    var pluginInfo (const File& f)
    {
        auto* p = engine->getPlugin();
        Array<var> programs;
        for (int i = 0; i < p->getNumPrograms(); ++i) programs.add (p->getProgramName (i));
        return object ({ { "name", p->getName() }, { "version", desc.version }, { "path", f.getFullPathName() },
                         { "latencySamples", p->getLatencySamples() }, { "hasEditor", p->hasEditor() }, { "programs", programs } });
    }

    String showEditor (bool show)
    {
        auto* p = engine->getPlugin();
        if (! show) { if (editor) editor->setVisible (false); return {}; }
        if (p == nullptr) return "no plug-in loaded";
        if (editor == nullptr)
        {
            if (! p->hasEditor()) return "the plug-in has no editor";
            auto* e = p->createEditorAndMakeActive();
            if (e == nullptr) return "the plug-in's editor failed to open";
            editor = std::make_unique<EditorWindow> (e, [] { emit (object ({ { "event", "editor" }, { "visible", false } })); });
        }
        editor->setVisible (true);
#if JUCE_MAC
        Process::makeForegroundProcess(); // the click was in Ping Floyd: bring the editor in front of it
#endif
        editor->toFront (true);
        return {};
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

    void timerCallback() override
    {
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
    AudioDeviceManager devices;
    std::unique_ptr<Engine> engine;
    std::unique_ptr<EditorWindow> editor;
    PluginDescription desc;
    bool nullOpen = false;
    int nullBuffer = 64;
};

START_JUCE_APPLICATION (App)
