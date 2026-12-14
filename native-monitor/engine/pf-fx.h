// pf-fx.h: pf-host's built-in effects (Reverb, Delay, EQ, Compressor) on JUCE's juce_dsp. Each is a plain
// AudioProcessor that sits in a strip's rack like a hosted plug-in: uid "builtin:<name>", no file, so anyone gets good
// effects without installing a VST3. Their state is their parameters as JSON ({"size": 0.5, ...}), saved and restored
// through the rack like any plug-in's state; their window is JUCE's generic sliders. Real-time safe: every allocation
// happens in prepareToPlay; processBlock only reads the parameters (atomics) and computes. 0 latency, no randomness.
// JUCE's Reverb is the public-domain Freeverb algorithm. Included by pf-host.cpp after JuceHeader.h (using namespace juce).
#pragma once

class PfFx : public AudioProcessor
{
public:
    explicit PfFx (const String& n)
        : AudioProcessor (BusesProperties().withInput ("In", AudioChannelSet::stereo()).withOutput ("Out", AudioChannelSet::stereo())), name (n) {}

    const String getName() const override { return name; }
    void prepareToPlay (double r, int b) override { prep ({ r, (uint32) jmax (b, 1), 2 }); }
    void releaseResources() override {}
    void processBlock (AudioBuffer<float>& b, MidiBuffer&) override
    {
        const ScopedNoDenormals noDenormals;
        if (b.getNumChannels() >= 2) run (b.getWritePointer (0), b.getWritePointer (1), b.getNumSamples());
    }
    double getTailLengthSeconds() const override { return 0; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    AudioProcessorEditor* createEditor() override { return new GenericAudioProcessorEditor (*this); }
    bool hasEditor() const override { return true; }
    int getNumPrograms() override { return 1; }
    int getCurrentProgram() override { return 0; }
    void setCurrentProgram (int) override {}
    const String getProgramName (int) override { return {}; }
    void changeProgramName (int, const String&) override {}

    void getStateInformation (MemoryBlock& mb) override
    {
        auto* o = new DynamicObject();
        for (auto* p : getParameters()) if (auto* f = dynamic_cast<AudioParameterFloat*> (p)) o->setProperty (f->getParameterID(), f->get());
        const auto s = JSON::toString (var (o), true);
        mb.replaceAll (s.toRawUTF8(), s.getNumBytesAsUTF8());
    }
    // unknown keys are ignored, values clamped to each parameter's range
    void setStateInformation (const void* d, int n) override
    {
        const auto v = JSON::parse (String::fromUTF8 (static_cast<const char*> (d), n));
        for (auto* p : getParameters())
            if (auto* f = dynamic_cast<AudioParameterFloat*> (p))
                if (const auto& x = v[f->getParameterID().toRawUTF8()]; x.isDouble() || x.isInt() || x.isInt64())
                    *f = (float) x;
    }

protected:
    AudioParameterFloat* param (const char* id, const char* label, NormalisableRange<float> range, float def, const char* unit = "")
    {
        auto* p = new AudioParameterFloat (ParameterID { id, 1 }, label, range, def, AudioParameterFloatAttributes().withLabel (unit));
        addParameter (p);
        return p;
    }
    virtual void prep (const dsp::ProcessSpec&) = 0; // message thread (or the device's start): allocate here
    virtual void run (float* l, float* r, int n) = 0;  // the audio thread: no allocation, no locks
    String name;
};

// Freeverb (juce::Reverb). mix crossfades dry and wet: 1 is all reverb (an effects bus), 0 none.
struct PfReverb final : PfFx
{
    PfReverb() : PfFx ("Reverb") {}
    AudioParameterFloat* size = param ("size", "Size", { 0, 1 }, 0.5f);
    AudioParameterFloat* damping = param ("damping", "Damping", { 0, 1 }, 0.5f);
    AudioParameterFloat* width = param ("width", "Width", { 0, 1 }, 1.0f);
    AudioParameterFloat* mix = param ("mix", "Mix", { 0, 1 }, 0.3f);
    Reverb verb;

    void prep (const dsp::ProcessSpec& s) override { verb.setSampleRate (s.sampleRate); verb.reset(); set(); }
    void set()
    {
        Reverb::Parameters p;
        p.roomSize = size->get(); p.damping = damping->get(); p.width = width->get(); p.freezeMode = 0;
        p.wetLevel = mix->get() / 3.0f; p.dryLevel = (1.0f - mix->get()) / 2.0f; // Reverb scales wet by 3 and dry by 2
        verb.setParameters (p); // only gain targets and coefficients: no allocation
    }
    void run (float* l, float* r, int n) override
    {
        const auto& p = verb.getParameters();
        if (p.roomSize != size->get() || p.damping != damping->get() || p.width != width->get() || p.wetLevel != mix->get() / 3.0f) set();
        verb.processStereo (l, r, n);
    }
};

// An echo: time in ms, feedback, mix (a dry/wet crossfade). The time glides over 50 ms when changed.
struct PfDelay final : PfFx
{
    PfDelay() : PfFx ("Delay") {}
    AudioParameterFloat* time = param ("time", "Time", { 1, 2000, 1 }, 350, "ms");
    AudioParameterFloat* feedback = param ("feedback", "Feedback", { 0, 0.95f }, 0.35f);
    AudioParameterFloat* mix = param ("mix", "Mix", { 0, 1 }, 0.3f);
    dsp::DelayLine<float, dsp::DelayLineInterpolationTypes::Linear> line;
    SmoothedValue<float> d;
    double rate = 48000;

    float samples() const { return (float) (time->get() * rate / 1000.0); }
    void prep (const dsp::ProcessSpec& s) override
    {
        rate = s.sampleRate;
        line.setMaximumDelayInSamples ((int) (2.0 * rate) + 1);
        line.prepare (s);
        d.reset (rate, 0.05);
        d.setCurrentAndTargetValue (samples());
    }
    void run (float* l, float* r, int n) override
    {
        d.setTargetValue (samples());
        const float fb = feedback->get(), m = mix->get();
        for (int i = 0; i < n; ++i)
        {
            const float t = d.getNextValue();
            float* x[] = { l + i, r + i };
            for (int c = 0; c < 2; ++c)
            {
                const float y = line.popSample (c, t); // exactly t samples ago (popped before this sample's push)
                line.pushSample (c, *x[c] + fb * y);
                *x[c] = *x[c] * (1.0f - m) + y * m;
            }
        }
    }
};

// Three bands: a low shelf (120 Hz), a mid peak (its frequency, Q 1) and a high shelf (6 kHz), each ±12 dB.
struct PfEq final : PfFx
{
    PfEq() : PfFx ("EQ") { for (auto& b : f) b[1].coefficients = b[0].coefficients; } // both sides share a band's coefficients
    AudioParameterFloat* low = param ("low", "Low", { -12, 12 }, 0, "dB");
    AudioParameterFloat* mid = param ("mid", "Mid", { -12, 12 }, 0, "dB");
    AudioParameterFloat* freq = param ("freq", "Mid freq", { 40, 10000, 0, 0.3f }, 1000, "Hz");
    AudioParameterFloat* high = param ("high", "High", { -12, 12 }, 0, "dB");
    dsp::IIR::Filter<float> f[3][2];
    float was[4] {};
    double rate = 48000;

    void prep (const dsp::ProcessSpec& s) override
    {
        rate = s.sampleRate;
        set (true); // the first assignment allocates the coefficients' storage, and reset sizes each filter's state: here, not on the audio thread
        for (auto& b : f) for (auto& x : b) x.reset();
    }
    void set (bool force)
    {
        const float now[] = { low->get(), mid->get(), freq->get(), high->get() };
        if (! force && std::equal (now, now + 4, was)) return;
        std::copy (now, now + 4, was);
        using C = dsp::IIR::ArrayCoefficients<float>;
        *f[0][0].coefficients = C::makeLowShelf (rate, 120.0f, 0.707f, Decibels::decibelsToGain (now[0]));
        *f[1][0].coefficients = C::makePeakFilter (rate, jmin (now[2], (float) rate * 0.45f), 1.0f, Decibels::decibelsToGain (now[1]));
        *f[2][0].coefficients = C::makeHighShelf (rate, 6000.0f, 0.707f, Decibels::decibelsToGain (now[3]));
    }
    void run (float* l, float* r, int n) override
    {
        set (false);
        for (auto& b : f)
            for (int i = 0; i < n; ++i) { l[i] = b[0].processSample (l[i]); r[i] = b[1].processSample (r[i]); }
    }
};

// juce::dsp::Compressor (a peak envelope per side) and a makeup gain.
struct PfComp final : PfFx
{
    PfComp() : PfFx ("Compressor") {}
    AudioParameterFloat* threshold = param ("threshold", "Threshold", { -60, 0 }, -18, "dB");
    AudioParameterFloat* ratio = param ("ratio", "Ratio", { 1, 20, 0, 0.5f }, 4);
    AudioParameterFloat* attack = param ("attack", "Attack", { 0.1f, 100, 0, 0.4f }, 5, "ms");
    AudioParameterFloat* release = param ("release", "Release", { 10, 1000, 0, 0.4f }, 150, "ms");
    AudioParameterFloat* makeup = param ("makeup", "Makeup", { 0, 24 }, 0, "dB");
    dsp::Compressor<float> c;

    void set() { c.setThreshold (threshold->get()); c.setRatio (ratio->get()); c.setAttack (attack->get()); c.setRelease (release->get()); }
    void prep (const dsp::ProcessSpec& s) override { c.prepare (s); set(); c.reset(); }
    void run (float* l, float* r, int n) override
    {
        set(); // a few exp()s: no allocation
        const float g = Decibels::decibelsToGain (makeup->get());
        for (int i = 0; i < n; ++i) { l[i] = c.processSample (0, l[i]) * g; r[i] = c.processSample (1, r[i]) * g; }
    }
};

// A built-in by its uid, or null
static std::unique_ptr<AudioProcessor> pfFx (const String& uid)
{
    if (uid == "builtin:reverb") return std::make_unique<PfReverb>();
    if (uid == "builtin:delay") return std::make_unique<PfDelay>();
    if (uid == "builtin:eq") return std::make_unique<PfEq>();
    if (uid == "builtin:compressor") return std::make_unique<PfComp>();
    return nullptr;
}
