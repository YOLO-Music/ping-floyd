// PfSynth: pf-host's built-in instrument (Keys, Bass, Pad, Drums), our own simple synthesis: no samples, no third-party
// code. An AudioProcessor, so a render drives it exactly like a VST3 instrument. Deterministic: the same notes always
// make the same samples (its noise is a per-voice LCG seeded by the key). Included by pf-host.cpp after JuceHeader.h.
#pragma once

class PfSynth final : public AudioProcessor
{
public:
    enum Kind { keys, bass, pad, drums };
    static int kindOf (const String& s) { return StringArray { "keys", "bass", "pad", "drums" }.indexOf (s); }

    explicit PfSynth (Kind k) : AudioProcessor (BusesProperties().withOutput ("Out", AudioChannelSet::stereo(), true)), kind (k) {}

    const String getName() const override { return "PfSynth"; }
    void prepareToPlay (double sr, int) override { rate = sr; for (auto& v : voices) v.on = false; }
    void releaseResources() override {}
    double getTailLengthSeconds() const override { return 2; }
    bool acceptsMidi() const override { return true; }
    bool producesMidi() const override { return false; }
    AudioProcessorEditor* createEditor() override { return nullptr; }
    bool hasEditor() const override { return false; }
    int getNumPrograms() override { return 1; }
    int getCurrentProgram() override { return 0; }
    void setCurrentProgram (int) override {}
    const String getProgramName (int) override { return {}; }
    void changeProgramName (int, const String&) override {}
    void getStateInformation (MemoryBlock&) override {}
    void setStateInformation (const void*, int) override {}

    void processBlock (AudioBuffer<float>& buf, MidiBuffer& midi) override
    {
        ScopedNoDenormals noDenormals;
        buf.clear();
        const int n = buf.getNumSamples();
        int at = 0;
        for (const auto m : midi)
        {
            const int k = jlimit (at, n, m.samplePosition);
            render (buf, at, k);
            at = k;
            const auto msg = m.getMessage();
            if (msg.isNoteOn()) noteOn (msg.getNoteNumber(), msg.getFloatVelocity());
            else if (msg.isNoteOff()) noteOff (msg.getNoteNumber());
        }
        render (buf, at, n);
        for (int ch = 0; ch < buf.getNumChannels(); ++ch) // a soft clip: chords and stacked drums never pass full scale
            for (auto* p = buf.getWritePointer (ch), *e = p + n; p < e; ++p) *p = std::tanh (*p);
    }

private:
    static constexpr int VOICES = 32;
    static constexpr double TAU = MathConstants<double>::twoPi, PI = MathConstants<double>::pi;

    // The trapezoidal state-variable filter (Andrew Simper's published technique): g = tan(pi fc / rate), k = 1 / Q
    struct Svf
    {
        float s1 = 0, s2 = 0, lp = 0, bp = 0, hp = 0;
        void run (float x, float g, float k)
        {
            const float a1 = 1 / (1 + g * (g + k)), a2 = g * a1, a3 = g * a2, v3 = x - s2;
            bp = a1 * s1 + a2 * v3;
            lp = s2 + a2 * s1 + a3 * v3;
            s1 = 2 * bp - s1;
            s2 = 2 * lp - s2;
            hp = x - k * bp - lp;
        }
    };

    struct Voice
    {
        bool on = false, held = false;
        int key = 0;
        int64 age = 0, left = 0; // samples since note-on; a drum's samples still to play
        float vel = 0, f = 0;    // velocity 0-1, frequency
        float a = 0, d = 1, r = 1, e2 = 1, e3 = 1; // attack ramp, decay, release, two more decaying envelopes
        float kd = 1, kr = 1, k2 = 1, k3 = 1;       // their per-sample factors
        double ph[7] {}; // oscillator phases (cycles): a cymbal's six squares, then its bell
        uint32 seed = 1;
        Svf fl, fr;
        float noise() { seed = seed * 1664525u + 1013904223u; return (float) (int32) seed / 2147483648.0f; }
    };

    float coef (double seconds) const { return (float) std::exp (-1.0 / (seconds * rate)); } // e^-1 per `seconds`
    float tanOf (double fc) const { return (float) std::tan (PI * jmin (fc, 0.45 * rate) / rate); }
    // polyBLEP: rounds off a naive saw's or square's jump, so they don't alias
    static float blep (double t, double dt)
    {
        if (t < dt) { t /= dt; return (float) (t + t - t * t - 1); }
        if (t > 1 - dt) { t = (t - 1) / dt; return (float) (t * t + t + t + 1); }
        return 0;
    }
    static float saw (double& ph, double dt) { const float y = (float) (2 * ph - 1) - blep (ph, dt); ph += dt; ph -= std::floor (ph); return y; }
    float metal (Voice& v) const // six square waves at a cymbal's inharmonic ratios
    {
        static const float fs[6] = { 205.3f, 304.4f, 369.6f, 522.7f, 540.0f, 800.0f };
        float y = 0;
        for (int i = 0; i < 6; ++i) { v.ph[i] += fs[i] * 1.7 / rate; v.ph[i] -= std::floor (v.ph[i]); y += v.ph[i] < 0.5 ? 1.0f : -1.0f; }
        return y / 6;
    }

    void noteOn (int key, float vel)
    {
        if (kind == drums && (key == 42 || key == 44)) // a closed hat chokes the open one (a 3 ms fade, no click)
            for (auto& v : voices) if (v.on && v.key == 46) { v.k3 = jmin (v.k3, coef (0.003)); v.left = jmin<int64> (v.left, (int64) (0.04 * rate)); }
        Voice* v = nullptr;
        for (auto& x : voices) if (! x.on) { v = &x; break; }
        if (v == nullptr) { v = &voices[0]; for (auto& x : voices) if (x.age > v->age) v = &x; } // all busy: the oldest goes
        *v = Voice {};
        v->on = v->held = true;
        v->key = key;
        v->vel = vel;
        v->f = 440.0f * std::pow (2.0f, (key - 69) / 12.0f);
        v->seed = 0x9E3779B9u ^ ((uint32) key * 2654435761u);
        if (kind == keys) { v->kd = coef (key < 60 ? 2.2 : 1.4); v->k2 = coef (0.6); v->k3 = coef (0.05); v->kr = coef (0.08); }
        if (kind == bass) { v->kd = coef (3.0); v->k2 = coef (0.25); v->kr = coef (0.06); }
        if (kind == pad) v->kr = coef (0.5);
        if (kind == drums) drum (*v);
    }
    void noteOff (int key)
    {
        if (kind == drums) return; // one-shots
        Voice* v = nullptr; // the oldest held voice of that key (first in, first out)
        for (auto& x : voices) if (x.on && x.held && x.key == key && (v == nullptr || x.age > v->age)) v = &x;
        if (v != nullptr) v->held = false;
    }

    // A drum (General MIDI's map): d its body, e2 a pitch sweep, e3 its noise; it plays until the slowest is at -100 dB
    void drum (Voice& v)
    {
        double body = 0, sweep = 0.01, hiss = 0.01;
        switch (v.key)
        {
            case 35: case 36: body = 0.30; sweep = 0.04; hiss = 0.003; break;  // kick
            case 38: case 40: body = 0.08; hiss = 0.16; v.f = 185; break;       // snare
            case 37: body = 0.012; hiss = 0.01; v.f = 1700; break;              // rim
            case 39: hiss = 0.15; break;                                        // clap
            case 42: hiss = 0.045; break;                                       // closed hat
            case 44: hiss = 0.03; break;                                        // pedal hat
            case 46: hiss = 0.35; break;                                        // open hat
            case 41: case 43: case 45: case 47: case 48: case 50:               // toms
                body = 0.35; sweep = 0.05; v.f = 82.0f * std::pow (2.0f, (v.key - 41) / 12.0f); break;
            case 49: case 57: hiss = 1.2; break;                                // crash
            case 51: case 59: body = 0.4; hiss = 0.9; v.f = 2800; break;        // ride (and its bell)
            default: v.on = false; return;                                      // not in the kit: silent
        }
        v.d = body > 0 ? 1.0f : 0.0f;
        v.kd = body > 0 ? coef (body) : 0;
        v.k2 = coef (sweep);
        v.k3 = coef (hiss);
        v.left = (int64) (11.5 * jmax (body, hiss) * rate) + 1;
    }

    void render (AudioBuffer<float>& b, int from, int to)
    {
        auto* L = b.getWritePointer (0);
        auto* R = b.getNumChannels() > 1 ? b.getWritePointer (1) : nullptr;
        for (auto& v : voices)
            for (int i = from; i < to && v.on; ++i)
            {
                float l = 0, r = 0;
                tick (v, l, r);
                L[i] += l;
                if (R != nullptr) R[i] += r;
            }
    }

    void tick (Voice& v, float& l, float& r)
    {
        const double dt = v.f / rate;
        if (! v.held) v.r *= v.kr;
        switch (kind)
        {
            case keys: // 2-op FM electric piano: a ratio-1 modulator whose index falls, and a ratio-14 tine for the attack
            {
                v.a = jmin (1.0f, v.a + (float) (1 / (0.002 * rate)));
                const double tine = 0.8 * v.vel * jmax (0.0, 1 - 14 * v.f / (0.45 * rate)); // none where it would alias (from about C6)
                const double mod = (1.2 + 2.5 * v.vel) * v.e2 * std::sin (TAU * v.ph[1]) + tine * v.e3 * std::sin (TAU * v.ph[2]);
                l = r = (float) std::sin (TAU * v.ph[0] + mod) * v.a * v.d * v.r * (0.15f + 0.3f * v.vel);
                v.ph[0] += dt; v.ph[1] += dt; v.ph[2] += 14 * dt;
                for (int i = 0; i < 3; ++i) v.ph[i] -= std::floor (v.ph[i]);
                v.d *= v.kd; v.e2 *= v.k2; v.e3 *= v.k3;
                break;
            }
            case bass: // saw + square into a resonant low-pass whose cutoff falls
            {
                v.a = jmin (1.0f, v.a + (float) (1 / (0.003 * rate)));
                const float sq = (v.ph[1] < 0.5 ? 1.0f : -1.0f) + blep (v.ph[1], dt) - blep (std::fmod (v.ph[1] + 0.5, 1.0), dt);
                v.ph[1] += dt; v.ph[1] -= std::floor (v.ph[1]);
                v.fl.run (saw (v.ph[0], dt) + 0.5f * sq, tanOf (2.0 * v.f + 120 + 2500.0 * v.vel * v.e2), 0.7f);
                l = r = v.fl.lp * v.a * v.d * v.r * (0.15f + 0.25f * v.vel);
                v.d *= v.kd; v.e2 *= v.k2;
                break;
            }
            case pad: // three detuned saws (-8, 0, +8 cents), slow attack and release, a fixed low-pass, spread left to right
            {
                v.a = jmin (1.0f, v.a + (float) (1 / (0.35 * rate)));
                const float s0 = saw (v.ph[0], dt * 0.99538), s1 = saw (v.ph[1], dt), s2 = saw (v.ph[2], dt * 1.00463), g = tanOf (2200);
                v.fl.run (s0 + 0.7f * s1, g, 1.2f);
                v.fr.run (s2 + 0.7f * s1, g, 1.2f);
                const float amp = v.a * v.r * (0.05f + 0.1f * v.vel);
                l = v.fl.lp * amp;
                r = v.fr.lp * amp;
                break;
            }
            case drums:
            {
                const int k = v.key;
                const float n = v.noise();
                float y;
                if (k == 35 || k == 36 || k == 41 || k == 43 || k == 45 || k == 47 || k == 48 || k == 50) // kick, toms: a falling sine
                {
                    const bool kick = k <= 36;
                    v.ph[0] += (kick ? 50 + 110 * v.e2 : v.f * (1 + 0.6f * v.e2)) / rate;
                    y = (float) std::sin (TAU * v.ph[0]) * v.d * (kick ? 0.9f : 0.7f) + (kick ? 0.3f * n * v.e3 : 0.0f);
                }
                else if (k == 37 || k == 38 || k == 40) // snare, rim: a tone and high-passed noise
                {
                    v.ph[0] += v.f / rate;
                    v.fl.run (n, tanOf (1500), 1.4f);
                    y = 0.45f * (float) std::sin (TAU * v.ph[0]) * v.d + 0.3f * v.fl.hp * v.e3;
                }
                else if (k == 39) // clap: three bursts 10 ms apart, then its tail
                {
                    v.fl.run (n, tanOf (1200), 2.0f);
                    const double t = (double) v.age / rate;
                    y = 1.2f * v.fl.bp * (t < 0.03 ? (float) std::exp (-std::fmod (t, 0.01) / 0.003) : v.e3);
                }
                else // hats and cymbals: metal and noise through a high-pass; a ride also rings its bell
                {
                    const bool hat = k == 42 || k == 44 || k == 46, ride = k == 51 || k == 59;
                    v.fl.run (0.6f * metal (v) + 0.5f * n, tanOf (hat ? 7000 : ride ? 3000 : 4000), 1.0f);
                    y = v.fl.hp * v.e3 * (hat ? 0.45f : 0.3f);
                    if (ride) { v.ph[6] += v.f / rate; y += 0.08f * (float) std::sin (TAU * v.ph[6]) * v.d; }
                }
                l = r = y * (0.3f + 0.7f * v.vel);
                v.d *= v.kd; v.e2 *= v.k2; v.e3 *= v.k3;
                if (--v.left <= 0) v.on = false;
                break;
            }
        }
        ++v.age;
        if (kind != drums && ! v.held && v.r < 1e-5f) v.on = false; // released, down to -100 dB
        if (kind == keys && v.d < 1e-5f) v.on = false;              // a held key that died away
    }

    Kind kind;
    double rate = 48000;
    Voice voices[VOICES];
};
