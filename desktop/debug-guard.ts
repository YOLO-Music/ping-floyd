// #567: on a Mac, a program that launches us with a debugging or launcher switch would record with our mic, camera and
// screen grants (debug-switch.ts). Quit before anything else loads. Mac only: Windows has no per-app grant to borrow,
// and its release smoke test drives the shipped exe over CDP. allowDebugSwitches: native-mac.yml's test builds only
// (-c.extraMetadata), sealed in the signed asar, so nobody can turn it on in a shipped app without breaking the signature.
// Read at run time, not require('../package.json'): esbuild would inline the source's, without the test builds' flag.
// main.ts imports this first: nothing else of ours has loaded when it quits.
import electron from 'electron';
import path from 'path';
import { debugSwitch } from './debug-switch.ts';
const { app } = electron;

const badSwitch =
  process.platform === 'darwin' && app.isPackaged && !(require(path.join(app.getAppPath(), 'package.json')) as { allowDebugSwitches?: boolean }).allowDebugSwitches && debugSwitch(process.argv);
if (badSwitch) {
  console.error(`Ping Floyd: refusing to start with ${badSwitch.split('=')[0]}`);
  app.exit(1);
}
