// pf-host's Windows process settings, in a file of their own: windows.h's names (Rectangle, min, max…) clash with JUCE's
// in pf-host.cpp. Licence: AGPLv3 (see ../LICENSE.md).
#ifndef WIN32_LEAN_AND_MEAN
 #define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#ifndef PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION
 #define PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION 0x4 // Windows 11 SDK (10.0.22000)
#endif

void pfNoPowerThrottling();

// Windows 11 may ignore a windowless, inaudible process's 1 ms timer (JUCE asks for it at start) and run it in
// efficiency mode. pf-host has no visible window and ASIO is invisible to Windows, so its PCM feed's 1 ms wait could
// stretch to 15.6 ms and bunch the call's chunks (#762). Opt out of both, as Microsoft's SetProcessInformation docs show.
// One call per flag: Windows 10 refuses the timer flag (new in 11), and a combined mask would lose the speed one too.
void pfNoPowerThrottling()
{
    const ULONG flags[] = { PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION };
    for (const ULONG flag : flags)
    {
        PROCESS_POWER_THROTTLING_STATE s {};
        s.Version = PROCESS_POWER_THROTTLING_CURRENT_VERSION;
        s.ControlMask = flag;
        s.StateMask = 0; // controlled and off: high QoS, timer requests honoured
        SetProcessInformation (GetCurrentProcess(), ProcessPowerThrottling, &s, sizeof (s));
    }
}
