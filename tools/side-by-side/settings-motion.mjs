// Motion, frame against frame (#1622): the join dialog opening and closing, a switch flipping, the status menu and a
// notice. Today's animations are paused and seeked; Next's clock is held (`frames`). Today's own timings are printed.
const AT = [0, 60, 120, 240];
const wait = (ms) => ({ do: 'wait', label: 'Messages', at: ms });
const frames = (name, at = AT) => ({ do: 'frames', path: `SHOT/${name}`, at });
export default {
  async today(page, sleep) {
    const play = async (name, trigger, at = AT) => {
      const info = await page.run(`${trigger}; const all = document.getAnimations().filter((a) => a.timeline === document.timeline); all.forEach((a) => a.pause()); window.held = all;
        return all.map((a) => { const t = a.effect.getTiming(), k = a.effect.getKeyframes()[0];
          return [a.effect.target?.id || a.effect.target?.className, a.transitionProperty || a.animationName, t.duration, t.easing === 'linear' ? k.easing : t.easing].join(' '); }).join(' | ')`);
      console.log(`today ${name}: ${info}`);
      for (const ms of at) {
        await page.run(`window.held.forEach((a) => { a.currentTime = ${ms}; })`);
        await page.shot(`${name}-${ms}`);
      }
      await page.run(`window.held.forEach((a) => a.finish())`);
      await sleep(600);
    };
    await play('open', `$('#rail-add').click()`);
    await play('close', `$('#room-dialog').close()`, [0, 70, 140]);
    await play('status', `$('#me-pic').click()`);
    await page.run(`$$('[popover]:popover-open').forEach((p) => p.hidePopover())`);
    await sleep(600);
    await page.run(`$('#me-settings').click()`);
    await sleep(400);
    await page.run(`$('#user-settings .set-items button[data-for="us-notify-title"]').click()`);
    await sleep(600);
    await play('switch', `$('#user-settings .set-section.shown .us-dnd').click()`);
  },
  next: [
    { do: 'tap', label: 'Join another room' }, frames('open'), wait(200),
    { do: 'key', key: 'escape' }, frames('close', [0, 70, 140]), wait(200),
    { do: 'tap', label: 'Your status' }, frames('status'), { do: 'key', key: 'escape' }, wait(400),
    { do: 'tap', label: 'User settings' }, wait(500),
    { do: 'tap', label: 'Notifications' }, wait(400),
    { do: 'tap', label: 'Do Not Disturb' }, frames('switch')
  ]
};
