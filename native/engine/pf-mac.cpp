// pf-host's CoreAudio property reads, in a file of their own: CoreAudio's AudioBuffer and Point clash with JUCE's names in
// pf-host.cpp. Licence: AGPLv3 (see ../LICENSE.md).
#include <CoreAudio/CoreAudio.h>
#include <cstring>

bool pfMacLatency (const char* name, bool input, int terms[3], double& rate);

template <typename T> static bool get (AudioObjectID o, AudioObjectPropertySelector sel, AudioObjectPropertyScope scope, T& v)
{
    const AudioObjectPropertyAddress a { sel, scope, kAudioObjectPropertyElementMain };
    UInt32 n = sizeof v;
    return AudioObjectGetPropertyData (o, &a, 0, nullptr, &n, &v) == noErr;
}

// The device named `name` (UTF-8, as JUCE lists it), one direction: its latency, safety offset and its first stream's latency
// (as JUCE: on an Audio MIDI Setup aggregate of an interface and a MacBook mic, the slowest would put the interface's takes
// ~50 ms early), in its own samples, and its nominal rate. False: no device of that name with streams that way.
bool pfMacLatency (const char* name, bool input, int terms[3], double& rate)
{
    const auto scope = input ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput;
    AudioObjectID ids[256];
    UInt32 n = sizeof ids;
    const AudioObjectPropertyAddress all { kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain };
    if (AudioObjectGetPropertyData (kAudioObjectSystemObject, &all, 0, nullptr, &n, ids) != noErr) return false;
    for (UInt32 i = 0; i < n / sizeof (AudioObjectID); ++i)
    {
        CFStringRef cf = nullptr;
        if (! get (ids[i], kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal, cf) || cf == nullptr) continue;
        char buf[512];
        const bool match = CFStringGetCString (cf, buf, sizeof buf, kCFStringEncodingUTF8) && std::strcmp (buf, name) == 0;
        CFRelease (cf);
        if (! match) continue;
        AudioStreamID streams[64];
        UInt32 sn = sizeof streams, stream = 0, latency = 0, safety = 0;
        const AudioObjectPropertyAddress sa { kAudioDevicePropertyStreams, scope, kAudioObjectPropertyElementMain };
        // none that way: maybe a same-name device of the other direction (an input-only and an output-only one), so go on
        if (AudioObjectGetPropertyData (ids[i], &sa, 0, nullptr, &sn, streams) != noErr || sn == 0) continue;
        get (streams[0], kAudioStreamPropertyLatency, kAudioObjectPropertyScopeGlobal, stream);
        get (ids[i], kAudioDevicePropertyLatency, scope, latency);
        get (ids[i], kAudioDevicePropertySafetyOffset, scope, safety);
        Float64 r = 0;
        if (! get (ids[i], kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, r) || r <= 0) return false;
        terms[0] = (int) latency; terms[1] = (int) safety; terms[2] = (int) stream; rate = r;
        return true;
    }
    return false;
}
