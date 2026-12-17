// use:longpress={(el) => …}: a finger held 350 ms (before Android starts its own text selection at ~400 ms) without
// moving, or a right-click / Android's long-press contextmenu, opens the element's menu once. The click the lifting
// finger may make afterwards is swallowed, so a long press never also taps.
export function longpress(node, fire) {
  let timer = 0,
    x = 0,
    y = 0,
    fired = false;
  const run = () => {
    fired = true;
    clearTimeout(timer);
    fire(node);
  };
  const cancel = () => clearTimeout(timer);
  const down = (e) => {
    fired = false;
    if (e.pointerType !== 'touch') return;
    ({ clientX: x, clientY: y } = e);
    timer = setTimeout(run, 350);
  };
  const move = (e) => Math.hypot(e.clientX - x, e.clientY - y) > 10 && cancel();
  const menu = (e) => {
    e.preventDefault();
    if (!fired) run(); // Android fires one after the timer already opened it
  };
  const click = (e) => {
    if (!fired || e.detail === 0) return;
    fired = false;
    e.preventDefault();
    e.stopImmediatePropagation();
  };
  const on = [['pointerdown', down], ['pointermove', move], ['pointerup', cancel], ['pointercancel', cancel], ['contextmenu', menu], ['click', click, true]];
  on.forEach(([t, f, c]) => node.addEventListener(t, f, c));
  return {
    update: (f) => (fire = f),
    destroy: () => (cancel(), on.forEach(([t, f, c]) => node.removeEventListener(t, f, c)))
  };
}
