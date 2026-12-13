// pf-host: Ping Floyd's native guitar engine, spike. Opens an audio interface (ASIO / WASAPI / CoreAudio / ALSA via
// JUCE), runs input channel 1 through a hosted VST3 plug-in (the TONE3000 plug-in by default) in the device callback,
// plays the result on the interface's outputs (the player's ears), and sends the same stereo to Ping Floyd as
// 16-bit 48 kHz interleaved PCM on stdout (the format renderer/app-audio.js plays). Stats go to stderr as JSON lines.
//
//   pf-host --list
//   pf-host [--type ASIO] [--device "Focusrite USB ASIO" | --in <name> --out <name>] [--buffer 64] [--rate 48000]
//           [--plugin "C:/Program Files/Common Files/VST3/TONE3000.vst3"] [--program n] [--state file] [--save-state file]
//           [--editor] [--feed] [--tone] [--secs 10]
//
// SAFETY (spike): OUT_GAIN is 0, so the interface outputs get exact silence. --tone swaps the input for a quiet
// 110 Hz DI-like tone so the plug-in output (feed/stats only) is non-silent without anyone playing.
#include <JuceHeader.h>
#include <cstdio>

#if JUCE_WINDOWS
 #include <fcntl.h>
 #include <io.h>
#endif

static constexpr float OUT_GAIN = 0.0f; // shortcut: the spike never plays to the interface; the feature makes this the Listen level

using namespace juce;

static void emit (const var& v) { std::fprintf (stderr, "%s\n", JSON::toString (v, true).toRawUTF8()); std::fflush (stderr); }

static String arg (const StringArray& a, const String& name, const String& fallback = {})
{
    const int i = a.indexOf (name);
    return i >= 0 && i + 1 < a.size() ? a[i + 1] : fallback;
}

class Engine final : public AudioIODeviceCallback, private Thread
{
public:
    Engine (std::unique_ptr<AudioPluginInstance> p, bool feedOn, bool toneOn)
        : Thread ("pf-feed"), plugin (std::move (p)), feed (feedOn), tone (toneOn) {}
    ~Engine() override { stopThread (2000); }

    void audioDeviceAboutToStart (AudioIODevice* d) override
    {
        rate = d->getCurrentSampleRate();
        block = d->getCurrentBufferSizeSamples();
        const int ch = jmax (2, plugin ? jmax (plugin->getTotalNumInputChannels(), plugin->getTotalNumOutputChannels()) : 2);
        work.setSize (ch, block);
        if (plugin) { plugin->setRateAndBufferSizeDetails (rate, block); plugin->prepareToPlay (rate, block); }
        if (feed) startThread (Thread::Priority::high);
    }

    void audioDeviceStopped() override { if (plugin) plugin->releaseResources(); }

    void audioDeviceIOCallbackWithContext (const float* const* in, int numIn, float* const* out, int numOut, int n,
                                           const AudioIODeviceCallbackContext&) override
    {
        const auto t0 = Time::getHighResolutionTicks();
        if (last) gapMax = jmax (gapMax, Time::highResolutionTicksToSeconds (t0 - last) * 1000.0), gapSum += Time::highResolutionTicksToSeconds (t0 - last) * 1000.0;
        last = t0;
        if (n > work.getNumSamples()) { for (int c = 0; c < numOut; ++c) FloatVectorOperations::clear (out[c], n); return; } // never allocate here

        AudioBuffer<float> buf (work.getArrayOfWritePointers(), work.getNumChannels(), n);
        for (int c = 0; c < buf.getNumChannels(); ++c)
        {
            if (tone) for (int i = 0; i < n; ++i) buf.setSample (c, i, 0.05f * (float) std::sin (phase + i * MathConstants<double>::twoPi * 110.0 / rate));
            else if (numIn > 0 && in[0] != nullptr) buf.copyFrom (c, 0, in[0], n); // guitar on In 1 into every plug-in input
            else buf.clear (c, 0, n);
        }
        phase = std::fmod (phase + n * MathConstants<double>::twoPi * 110.0 / rate, MathConstants<double>::twoPi);
        if (plugin) plugin->processBlock (buf, midi);
        midi.clear();

        const int outs = jmin (numOut, 2);
        for (int c = 0; c < numOut; ++c)
            if (out[c] != nullptr)
            {
                if (c < outs) FloatVectorOperations::copyWithMultiply (out[c], buf.getReadPointer (jmin (c, buf.getNumChannels() - 1)), OUT_GAIN, n);
                else FloatVectorOperations::clear (out[c], n);
            }
        peak = jmax (peak.load(), buf.getMagnitude (0, 0, n));
        if (feed) push (buf, n);
        ++callbacks;
        const double ms = Time::highResolutionTicksToSeconds (Time::getHighResolutionTicks() - t0) * 1000.0;
        workMax = jmax (workMax, ms); workSum += ms;
    }

    // stats since the last call, then reset
    var take()
    {
        auto* o = new DynamicObject();
        const int cb = callbacks.exchange (0);
        o->setProperty ("callbacks", cb);
        o->setProperty ("gapAvgMs", cb ? gapSum / cb : 0.0); o->setProperty ("gapMaxMs", gapMax);
        o->setProperty ("processAvgMs", cb ? workSum / cb : 0.0); o->setProperty ("processMaxMs", workMax);
        o->setProperty ("pluginPeak", peak.load());
        o->setProperty ("feedDropped", dropped.exchange (0));
        gapSum = gapMax = workSum = workMax = 0; peak = 0;
        return var (o);
    }

    std::unique_ptr<AudioPluginInstance> plugin;

private:
    // RT side of the feed: stereo float into a lock-free FIFO; the feed thread converts and writes stdout.
    void push (const AudioBuffer<float>& buf, int n)
    {
        const int r = buf.getNumChannels() > 1 ? 1 : 0;
        int s1, n1, s2, n2;
        if (fifo.getFreeSpace() < n) { dropped += n; return; }
        fifo.prepareToWrite (n, s1, n1, s2, n2);
        for (int i = 0; i < n1; ++i) { ring[2 * (s1 + i)] = buf.getSample (0, i); ring[2 * (s1 + i) + 1] = buf.getSample (r, i); }
        for (int i = 0; i < n2; ++i) { ring[2 * (s2 + i)] = buf.getSample (0, n1 + i); ring[2 * (s2 + i) + 1] = buf.getSample (r, n1 + i); }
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
            for (int i = 0; i < 2 * n1; ++i) pcm[i] = conv (ring[2 * s1 + i]);
            for (int i = 0; i < 2 * n2; ++i) pcm[2 * n1 + i] = conv (ring[2 * s2 + i]);
            fifo.finishedRead (n1 + n2);
            std::fwrite (pcm.data(), 2, pcm.size(), stdout);
            std::fflush (stdout);
        }
    }

    static constexpr int CHUNK = 480; // 10 ms at 48 kHz, as loopback-capture sends for Add app
    static constexpr int RING = 48000; // 1 s of stereo frames
    AbstractFifo fifo { RING };
    std::vector<float> ring = std::vector<float> (2 * RING);
    std::atomic<int> dropped { 0 };

    bool feed, tone;
    AudioBuffer<float> work;
    MidiBuffer midi;
    double rate = 48000, phase = 0;
    int block = 0;
    int64 last = 0;
    std::atomic<int> callbacks { 0 };
    double gapSum = 0, gapMax = 0, workSum = 0, workMax = 0;
    std::atomic<float> peak { 0 };
};

class EditorWindow final : public DocumentWindow
{
public:
    EditorWindow (AudioProcessorEditor* e) : DocumentWindow ("Ping Floyd amp", Colours::black, DocumentWindow::closeButton)
    {
        setUsingNativeTitleBar (true);
        setContentOwned (e, true);
        setTopLeftPosition (80, 80);
        setVisible (true);
    }
    void closeButtonPressed() override { JUCEApplication::quit(); }
};

class App final : public JUCEApplication, private Timer
{
public:
    const String getApplicationName() override { return "pf-host"; }
    const String getApplicationVersion() override { return "0.1.0"; }
    bool moreThanOneInstanceAllowed() override { return true; }

    void initialise (const String&) override
    {
#if JUCE_WINDOWS
        _setmode (_fileno (stdout), _O_BINARY); // PCM on stdout: no CRLF translation
#endif
        const auto a = getCommandLineParameterArray();
        if (a.contains ("--list")) { list(); quit(); return; }

        addDefaultFormatsToManager (formats);
        std::unique_ptr<AudioPluginInstance> plugin;
        const auto path = arg (a, "--plugin", File::getSpecialLocation (File::globalApplicationsDirectory)
                                                  .getChildFile ("Common Files/VST3/TONE3000.vst3").getFullPathName());
        const double rate = arg (a, "--rate", "48000").getDoubleValue();
        const int bufferSize = arg (a, "--buffer", "64").getIntValue();
        if (path != "none")
        {
            OwnedArray<PluginDescription> found;
            for (auto* f : formats.getFormats()) f->findAllTypesForFile (found, path);
            if (found.isEmpty()) return fail ("no plug-in in " + path);
            String error;
            const auto t0 = Time::getMillisecondCounterHiRes();
            plugin = formats.createPluginInstance (*found[0], rate, bufferSize, error);
            if (! plugin) return fail ("plug-in failed to load: " + error);
            auto* o = new DynamicObject();
            o->setProperty ("event", "plugin");
            o->setProperty ("name", plugin->getName());
            o->setProperty ("format", found[0]->pluginFormatName);
            o->setProperty ("version", found[0]->version);
            o->setProperty ("loadMs", Time::getMillisecondCounterHiRes() - t0);
            o->setProperty ("ins", plugin->getTotalNumInputChannels());
            o->setProperty ("outs", plugin->getTotalNumOutputChannels());
            o->setProperty ("latencySamples", plugin->getLatencySamples());
            o->setProperty ("hasEditor", plugin->hasEditor());
            Array<var> programs;
            for (int i = 0; i < plugin->getNumPrograms(); ++i) programs.add (plugin->getProgramName (i));
            o->setProperty ("programs", programs);
            if (const auto p = arg (a, "--program"); p.isNotEmpty()) plugin->setCurrentProgram (p.getIntValue());
            if (const auto s = arg (a, "--state"); s.isNotEmpty()) // a saved plug-in state (getStateInformation bytes)
            {
                MemoryBlock mb;
                File (s).loadFileAsData (mb);
                plugin->setStateInformation (mb.getData(), (int) mb.getSize());
            }
            o->setProperty ("latencyAfterState", plugin->getLatencySamples());
            emit (var (o));
        }

        engine = std::make_unique<Engine> (std::move (plugin), a.contains ("--feed"), a.contains ("--tone"));
        devices.getAvailableDeviceTypes(); // creates them
        devices.setCurrentAudioDeviceType (arg (a, "--type", "ASIO"), true);
        auto setup = devices.getAudioDeviceSetup();
        const auto name = arg (a, "--device");
        setup.inputDeviceName = arg (a, "--in", name.isNotEmpty() ? name : setup.inputDeviceName);
        setup.outputDeviceName = arg (a, "--out", name.isNotEmpty() ? name : setup.outputDeviceName);
        setup.sampleRate = rate;
        setup.bufferSize = bufferSize;
        setup.useDefaultInputChannels = setup.useDefaultOutputChannels = false;
        setup.inputChannels.clear(); setup.inputChannels.setBit (0);
        setup.outputChannels.clear(); setup.outputChannels.setRange (0, 2, true);
        if (auto err = devices.setAudioDeviceSetup (setup, true); err.isNotEmpty()) return fail ("device: " + err);
        auto* d = devices.getCurrentAudioDevice();
        if (d == nullptr) return fail ("no device open");
        {
            auto* o = new DynamicObject();
            o->setProperty ("event", "device");
            o->setProperty ("type", d->getTypeName());
            o->setProperty ("name", d->getName());
            o->setProperty ("rate", d->getCurrentSampleRate());
            o->setProperty ("buffer", d->getCurrentBufferSizeSamples());
            Array<var> sizes; for (auto s : d->getAvailableBufferSizes()) sizes.add (s);
            o->setProperty ("bufferSizes", sizes);
            o->setProperty ("inLatency", d->getInputLatencyInSamples());
            o->setProperty ("outLatency", d->getOutputLatencyInSamples());
            const int pl = engine->plugin ? engine->plugin->getLatencySamples() : 0;
            o->setProperty ("roundTripMs", (d->getInputLatencyInSamples() + d->getOutputLatencyInSamples() + pl) * 1000.0 / d->getCurrentSampleRate());
            emit (var (o));
        }
        devices.addAudioCallback (engine.get());

        if (a.contains ("--editor") && engine->plugin && engine->plugin->hasEditor())
            if (auto* e = engine->plugin->createEditorAndMakeActive())
            {
                editor = std::make_unique<EditorWindow> (e);
                auto* o = new DynamicObject();
                o->setProperty ("event", "editor");
                o->setProperty ("width", e->getWidth()); o->setProperty ("height", e->getHeight());
                const auto b = editor->getScreenBounds();
                o->setProperty ("screen", Array<var> { b.getX(), b.getY(), b.getWidth(), b.getHeight() });
                emit (var (o));
            }

        secondsLeft = arg (a, "--secs", "10").getIntValue();
        startTimer (1000);
    }

    void shutdown() override
    {
        stopTimer();
        if (const auto s = arg (getCommandLineParameterArray(), "--save-state"); s.isNotEmpty() && engine && engine->plugin)
        {
            MemoryBlock mb;
            engine->plugin->getStateInformation (mb);
            File (s).replaceWithData (mb.getData(), mb.getSize());
        }
        if (engine) devices.removeAudioCallback (engine.get());
        devices.closeAudioDevice();
        editor = nullptr;
        engine = nullptr;
    }

private:
    void timerCallback() override
    {
        auto v = engine->take();
        v.getDynamicObject()->setProperty ("event", "stats");
        v.getDynamicObject()->setProperty ("cpu", devices.getCpuUsage());
        v.getDynamicObject()->setProperty ("xruns", devices.getXRunCount());
        emit (v);
        if (--secondsLeft <= 0) quit();
    }

    void fail (const String& why)
    {
        auto* o = new DynamicObject(); o->setProperty ("event", "error"); o->setProperty ("message", why);
        emit (var (o));
        setApplicationReturnValue (1);
        quit();
    }

    void list()
    {
        AudioDeviceManager dm;
        Array<var> types;
        for (auto* t : dm.getAvailableDeviceTypes())
        {
            t->scanForDevices();
            auto* o = new DynamicObject();
            o->setProperty ("type", t->getTypeName());
            Array<var> ins, outs;
            for (auto& n : t->getDeviceNames (true)) ins.add (n);
            for (auto& n : t->getDeviceNames (false)) outs.add (n);
            o->setProperty ("inputs", ins); o->setProperty ("outputs", outs);
            types.add (var (o));
        }
        emit (types);
    }

    AudioPluginFormatManager formats;
    AudioDeviceManager devices;
    std::unique_ptr<Engine> engine;
    std::unique_ptr<EditorWindow> editor;
    int secondsLeft = 10;
};

START_JUCE_APPLICATION (App)
