# Licence of the native guitar engine (pf-host)

`engine/` (pf-host) is licensed under the **GNU Affero General Public License v3.0** (AGPLv3), https://www.gnu.org/licenses/agpl-3.0.html.

- It is built with **JUCE 9**, used under JUCE's AGPLv3 option (JUCE is dual-licensed: AGPLv3 or a commercial JUCE licence). A closed-source or commercial release of pf-host would need a commercial JUCE licence instead.
- Its ASIO support uses the **Steinberg ASIO SDK** that ships inside JUCE, under the SDK's GPLv3 option (compatible with AGPLv3).
- Anyone who receives a build of pf-host may ask for its source; this repository is that source.

The **TONE3000 plug-in** is not part of Ping Floyd and is not redistributed with it: each user installs it from https://www.tone3000.com/plugin/download, under TONE3000's own terms.

The rest of Ping Floyd (the Electron app) talks to pf-host only as a separate process over stdin/stdout/stderr.
