// A crash in the core is a wasm trap (panic = "abort"): nothing in it works again, so the page says so and lets the mic
// go. The tracks are kept here because a dead core can't be asked to close them.
const opened = [];

function crashed(e) {
  if (!(e instanceof WebAssembly.RuntimeError) || document.querySelector('dialog.crashed')) return;
  for (const s of opened) s.getTracks().forEach((t) => t.stop());
  const box = document.createElement('dialog');
  box.className = 'crashed';
  box.setAttribute('role', 'alertdialog');
  const text = document.createElement('p');
  text.textContent = 'Something broke. Reload the page.'; // never the error's own words: they may hold what people typed
  const reload = document.createElement('button');
  reload.className = 'primary';
  reload.textContent = 'Reload';
  reload.onclick = () => location.reload();
  box.append(text, reload);
  box.oncancel = (ev) => ev.preventDefault();
  box.onclose = () => box.showModal(); // a second Escape closes a dialog whatever `cancel` said
  document.body.append(box);
  box.showModal();
}

export function watchForCrash() {
  const media = navigator.mediaDevices;
  for (const k of ['getUserMedia', 'getDisplayMedia']) {
    const ask = media?.[k]?.bind(media);
    if (ask) media[k] = (c) => ask(c).then((s) => (opened.push(s), s));
  }
  addEventListener('error', (e) => crashed(e.error));
  addEventListener('unhandledrejection', (e) => crashed(e.reason));
}
