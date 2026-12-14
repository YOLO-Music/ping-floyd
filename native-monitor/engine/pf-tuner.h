// pf-tuner.h: the tuner of pf-host's strips. Our own YIN, written from the paper's description (A. de Cheveigné and
// H. Kawahara, "YIN, a fundamental frequency estimator for speech and music", JASA 111(4), 2002): the difference
// function, its cumulative mean normalized form, the first dip under an absolute threshold, then parabolic interpolation.
// The audio callback only copies the strip's input into a lock-free FIFO (push); the message thread drains it and runs
// the analysis (pitch), never the callback.
#pragma once
#include <JuceHeader.h>
#include <cmath>
#include <algorithm>
#include <vector>

struct PfTuner
{
    // a 2048-sample window, lags up to 1600 (30 Hz at 48 kHz: a 5-string bass's low B is 30.9 Hz), down to 1500 Hz
    static constexpr int W = 2048, TAU_MAX = 1600, N = W + TAU_MAX, RING = 8192;
    static constexpr double THRESHOLD = 0.15, QUIET = 1e-3; // QUIET: below -60 dBFS RMS there's nothing to tune

    // Audio thread: the strip's input (a mono input comes as the same channel twice; a stereo pair is averaged). What
    // doesn't fit is dropped: never blocks, never allocates.
    void push (const float* l, const float* r, int n)
    {
        int s1, n1, s2, n2;
        fifo.prepareToWrite (n, s1, n1, s2, n2);
        for (int i = 0; i < n1; ++i) ring[(size_t) (s1 + i)] = 0.5f * (l[i] + r[i]);
        for (int i = 0; i < n2; ++i) ring[(size_t) (s2 + i)] = 0.5f * (l[n1 + i] + r[n1 + i]);
        fifo.finishedWrite (n1 + n2);
    }

    // Message thread (the FIFO's only reader): forget what came before (a tuner just opened)
    void reset() { drain(); filled = 0; }

    // Message thread: the newest input's pitch in Hz; 0 for none (too quiet, not periodic, or not enough input yet)
    double pitch (double rate)
    {
        drain();
        return filled < N ? 0.0 : yin (hist.data(), rate, d);
    }

    // The analysis on N = W + TAU_MAX samples (d: scratch, resized here). Public for its own sake: no state.
    static double yin (const float* x, double rate, std::vector<double>& d)
    {
        double energy = 0;
        for (int j = 0; j < N; ++j) energy += (double) x[j] * x[j];
        if (std::sqrt (energy / N) < QUIET) return 0;
        d.assign ((size_t) TAU_MAX + 1, 0.0);
        const int tauMin = (int) (rate / 1500.0);
        double sum = 0, cmBest = 1;
        int best = -1, tau = 1;
        for (; tau <= TAU_MAX; ++tau)
        {
            double s = 0; // the difference function d(tau)
            for (int j = 0; j < W; ++j) { const double v = (double) x[j] - x[j + tau]; s += v * v; }
            d[(size_t) tau] = s;
            sum += s;
            const double cm = sum > 0 ? s * tau / sum : 1; // normalized by its mean over 1..tau
            if (best < 0 ? tau >= tauMin && cm < THRESHOLD : cm < cmBest) { best = tau; cmBest = cm; } // the first dip under the threshold...
            else if (best >= 0) break; // ...followed to its bottom (d(best + 1) is computed)
        }
        if (best < 0 || best >= TAU_MAX) return 0;
        // the true lag between samples: the vertex of the parabola through d around the dip (on d, not its normalized
        // form, whose running mean would pull it)
        const double a = d[(size_t) best - 1], b = d[(size_t) best], c = d[(size_t) best + 1], den = a - 2 * b + c;
        const double shift = best > 1 && den > 0 ? juce::jlimit (-1.0, 1.0, 0.5 * (a - c) / den) : 0.0;
        return rate / (best + shift);
    }

private:
    void drain()
    {
        int s1, n1, s2, n2;
        fifo.prepareToRead (fifo.getNumReady(), s1, n1, s2, n2);
        take (ring.data() + s1, n1);
        take (ring.data() + s2, n2);
        fifo.finishedRead (n1 + n2);
    }
    // the newest N samples, in order, at the end of hist
    void take (const float* x, int n)
    {
        if (n <= 0) return;
        if (n >= N) { std::copy (x + n - N, x + n, hist.begin()); filled = N; return; }
        std::copy (hist.begin() + n, hist.end(), hist.begin());
        std::copy (x, x + n, hist.end() - n);
        filled = juce::jmin (N, filled + n);
    }

    juce::AbstractFifo fifo { RING };
    std::vector<float> ring = std::vector<float> (RING), hist = std::vector<float> (N);
    std::vector<double> d;
    int filled = 0;
};
