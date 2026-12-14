// A real call between this machine and the Linux container (scripts/linux-docker/start.sh first).
// This machine hosts; the Linux app joins over the network, like a friend would.
const os = require('os');
const { launch, stop, page, check, sleep, TONE, INBOUND, STATE, failures } = require('../e2e');

const lanIp = Object.values(os.networkInterfaces()).flat().find((i) => i.family === 'IPv4' && !i.internal)?.address;
const VIDEO = INBOUND('video');

(async () => {
  const local = launch(9402, ['--host-lan']); // the container joins by LAN IP: test copies otherwise host on loopback only
  try {
    const H = await page(9402);
    const L = await page(9305, 120); // the emulated Linux app can take a while to start
    await sleep(1000);
    console.log('linux:', await L(`return navigator.userAgent.match(/\\(([^)]+)\\)/)[1]`), '| host ip:', lanIp);

    await H(`$('name').value = 'host'; $('password').value = 'pw'; $('host-btn').click();`);
    await sleep(800);
    await L(`$('name').value = 'linux'; $('password').value = 'pw'; $('address').value = '${lanIp}'; $('connect-form').requestSubmit();`);
    for (let i = 0; i < 40 && !(await L(`return state.joined`)); i++) await sleep(250);
    check('linux joins over the network', (await H(`return state.members.map((m) => m.name).join()`)) === 'host,linux');

    await L(`$('chat-input').value = 'hello from linux'; $('chat-form').requestSubmit();`);
    await sleep(800);
    check('chat linux -> host', (await H(`return [...document.querySelectorAll('#messages li p')].at(-1)?.textContent`)) === 'hello from linux');

    H(`$('voice-channel').click()`);
    L(`$('voice-channel').click()`);
    const t0 = Date.now();
    while ((await H(STATE)) !== 'connected' && Date.now() - t0 < 20000) await sleep(200);
    check('voice connects', (await H(STATE)) === 'connected', `${Date.now() - t0} ms`);
    await H(TONE);
    await L(TONE);
    await sleep(3000);
    check('linux hears host', (await L(INBOUND('audio')))[0]?.energy > 0.5);
    check('host hears linux', (await H(INBOUND('audio')))[0]?.energy > 0.5);

    const src = await L(`return (await window.pingFloyd.listSources()).find((s) => s.id.startsWith('screen'))`);
    check('linux lists a screen to share', !!src, src ? '' : 'empty: expected under x86_64 emulation on Apple Silicon (X11 shared memory); use arm64 there');
    if (src) {
      await L(`await rtc.startShare(${JSON.stringify({ id: src.id, name: src.name })}, { height: 1080, fps: 30, motion: true });`);
      await sleep(5000);
      const [v] = await H(VIDEO);
      check('host receives linux screen', v?.w > 0, `${v?.w}x${v?.h}`);
      await L(`rtc.stopShare()`);
    }
  } catch (e) {
    check('run', false, e.message);
  } finally {
    await stop(local);
  }
  process.exit(failures() ? 1 : 0);
})();
