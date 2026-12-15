// The Chromium switches that would let another program run code inside a packaged mac app and so borrow its mic,
// camera and screen grants (#567): remote debugging (CDP: script in the page, window.pingFloyd) and the launcher
// switches that start a program of the caller's choosing as our child process. Node's --inspect* is the
// EnableNodeCliInspectArguments fuse's job (build.electronFuses). Chromium takes a switch after "--" or "-", any case.
'use strict';
const DEBUG_SWITCH = /^--?(remote-debugging-|renderer-cmd-prefix|gpu-launcher|utility-cmd-prefix|browser-subprocess-path)/i;

/** @param {string[]} argv @returns {string | undefined} the first such switch */
const debugSwitch = (argv) => argv.find((a) => DEBUG_SWITCH.test(a));

module.exports = { debugSwitch };
