// ---------- scenes and strip presets (owner: "recall the whole suite of everything, and a sub layer … of each fader")
// A scene is the whole mix: every input in order (its source by id and name, Low latency, channel, trim, fader, pan, To call,
// Mute, noise, gate, Auto level, name, color), each Low latency strip's rack, and Protect. A strip preset is one strip's
// processing (its rack, trim, noise, gate, Auto level; its fader, pan, name and color if asked), loaded onto any strip of its
// kind. renderer/presets.ts says what they keep and checks what is read back. Both live in localStorage.scenes and
// localStorage.stripPresets (guests too; signed in they follow the account: sync.js). The racks' plug-in states stay on
// this computer: main's userData/presets/<id>.json (native-host.ts presetRun), never synced. A page module after
// mixer.js; renderMixer calls presetSettings for each strip's popover.
import './mixer.js';
import { rtc } from './rtc.js';
import { $, state, desktop, el } from './app.js';
import {
  scenesFrom,
  presetsFrom,
  SCENES_CHARS,
  PRESETS_CHARS,
  sceneInputs,
  SCENES_MAX,
  mixSig,
  recallScene,
  presetFits,
  PRESETS_MAX,
  presetFrom,
  presetOnto,
  goneFrom,
  GONE_MAX,
  lowOf
} from './presets.js';
import { announce, changeInputs, sourceName, renderMixer } from './mixer.js';
import { jam } from './jam.js';
import { askYes, acct } from './account.js';
import { ask } from './admin.js';
import { uiToggle, uiRow, uiMenu } from './ui.js';
import type { Input } from './mix.js';
import type { Scene, Preset } from './presets.js';
const savedScenes = () => scenesFrom(localStorage.scenes);
const savedPresets = () => presetsFrom(localStorage.stripPresets);
const presetCall = (args: Record<string, unknown>) => window.pingFloyd.native.call('preset', args);
const sceneSay = (text: string) => {
  $('scenes-status').textContent = text;
  $('scenes-dialog').open || announce(text);
}; // open: its own status line speaks
const scene: { busy: boolean; last: string | null } = { busy: false, last: null }; // busy: a load runs (arrowing through a select fires change at each step); last: the mix as last saved or loaded
// one load at a time: a second while one runs is ignored
const sceneOnce = async (run: () => Promise<unknown>) => {
  if (scene.busy) return;
  scene.busy = true;
  try {
    await run();
  } finally {
    scene.busy = false;
  }
};
// the lists back into localStorage, refused past what an account can sync
function keepScenes(list: Scene[]) {
  const text = JSON.stringify(list);
  if (text.length > SCENES_CHARS) throw new Error('No room for another scene: delete one first.');
  localStorage.scenes = text;
}
function keepPresets(list: Preset[]) {
  const text = JSON.stringify(list);
  if (text.length > PRESETS_CHARS) throw new Error('No room for another preset: delete one first.');
  localStorage.stripPresets = text;
}
// the racks of these strip keys copied into main's file for this scene or preset (desktop with pf-host only)
const saveRacks = (id: string, keys: string[]) => (rtc.nativeOk && keys.length ? presetCall({ do: 'save', id, keys }) : null);
// saved racks onto new strip keys: the keys that got one
const loadRacks = async (id: string, map: (string | undefined)[][]): Promise<string[]> =>
  rtc.nativeOk && map.length ? (await presetCall({ do: 'load', id, map }).catch(() => ({ loaded: [] }))).loaded : [];
const sceneTaking = () => typeof jam === 'object' && !!jam?.rec;

async function saveScene() {
  const list = savedScenes(),
    name = $('scene-name').value.trim() || `Scene ${list.length + 1}`;
  const item = { id: crypto.randomUUID(), name: name.slice(0, 40), at: Date.now(), inputs: sceneInputs(rtc.inputs), protect: rtc.protect };
  if (list.length >= SCENES_MAX) throw new Error(`${SCENES_MAX} scenes at most: delete one first.`);
  keepScenes([...list, item]); // throws when there's no room
  try {
    await saveRacks(
      item.id,
      item.inputs.flatMap((x) => (x.type && x.key ? [x.key] : []))
    );
  } catch (e) {
    keepScenes(list);
    throw e;
  }
  $('scene-name').value = '';
  scene.last = mixSig(rtc.inputs, rtc.protect);
  sceneSay(`Saved "${item.name}".`);
}
// Loads a scene in one rebuild. It asks first over a mix that no scene holds and wasn't just saved or loaded, and
// whenever a Low latency strip is there (plug-in tweaks can't be compared: never lose them silently). A device is found
// by its id, else its name, else the strip keeps the mixer's missing-device path; an effect that isn't installed is
// left out with the rack's own note (rackApply).
const loadScene = (id: string) =>
  sceneOnce(async () => {
    const item = savedScenes().find((s) => s.id === id);
    if (!item) return;
    if (sceneTaking()) return sceneSay('Stop the take first.');
    const { inputs, racks, skipped } = recallScene(item, {
      mics: (state.devices ?? []).filter((d) => d.kind === 'audioinput'),
      lowOk: rtc.nativeOk,
      appsOk: desktop,
      newKey: () => crypto.randomUUID()
    });
    // nothing left here (the web with only Low latency and app strips): loading would empty the mixer
    if (!inputs.length) return sceneSay(`"${item.name}" has no input this ${desktop ? 'computer' : 'device'} can use${skipped.length ? ` (${skipped.join(', ')})` : ''}: your mix stays as it is.`);
    const now = mixSig(rtc.inputs, rtc.protect);
    const kept = now === scene.last || savedScenes().some((s) => mixSig(s.inputs, s.protect ?? rtc.protect) === now);
    const question = !kept
      ? `Your mix now isn't saved as a scene. Load "${item.name}" anyway?`
      : rtc.inputs.some((x) => x.type) && `Load "${item.name}"? If you changed your effects since you saved or loaded a scene, those settings aren't saved.`;
    if (question && !(await askYes(question, 'Load'))) return;
    const loaded = await loadRacks(item.id, racks);
    const lost = inputs.filter((x) => x.type && !loaded.includes(x.key ?? '')).length;
    const old = rtc.inputs.map((x) => x.key).filter((k) => k && !inputs.some((x) => x.key === k));
    if (typeof item.protect === 'boolean' && item.protect !== rtc.protect) $('protect').click();
    if (typeof jam === 'object') {
      jam.routes.clear();
      jam.armed.clear();
    } // the old strips' tracks and arms
    await changeInputs(() => {
      rtc.inputs.splice(0, rtc.inputs.length, ...inputs);
      if (rtc.nativeOk) old.forEach((key) => window.pingFloyd.native.call('forget', { key }).catch(() => {})); // as the strip's × does
    });
    scene.last = mixSig(rtc.inputs, rtc.protect);
    sceneSay(
      [
        `Loaded "${item.name}".`,
        skipped.length && `Left out (not on this ${desktop ? 'computer' : 'device'}): ${skipped.join(', ')}.`,
        lost && `Plug-in settings for ${lost} Low latency input${lost > 1 ? 's are' : ' is'} on the computer that saved it.`
      ]
        .filter(Boolean)
        .join(' ')
    );
  });

// Strip presets in the ⋯ menu of each strip's settings (#639): Load (only presets of its kind: a Low latency rack goes only
// onto a Low latency strip), Save as preset… (a form at the bottom of the settings: its processing, its fader/name/color if
// switched on), Manage presets… (the Scenes dialog) and Reset strip
function presetSettings(input: Input, i: number, n: number, set: { pop: HTMLElement & { openers: HTMLElement[] } }) {
  const ok = savedPresets().filter((p) => presetFits(p, input));
  const name = el('input', { value: `${(input.name || sourceName(input)).slice(0, 30)} preset`, maxLength: 40, ariaLabel: `Input ${n} preset name` });
  const looks = uiToggle({ ariaLabel: `Input ${n} preset: include fader, pan, name and color` }); // its visible label in its name
  const save = el('button', { type: 'button', className: 'secondary', textContent: 'Save', ariaLabel: `Input ${n} save as preset` });
  save.onclick = () => {
    more.focus(); // the form is hidden again on the render that follows: focus stays in the header, not on the fader
    savePreset(input, name.value, looks.checked).catch((e) => sceneSay(e.message));
  };
  const cancel = el('button', { type: 'button', className: 'secondary', textContent: 'Cancel', ariaLabel: `Input ${n} cancel saving a preset` });
  cancel.onclick = () => {
    form.hidden = true;
    more.focus();
  };
  name.onkeydown = (e: KeyboardEvent) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      save.click();
    }
  };
  const form = el('div', { className: 'pop-body strip-presets', hidden: true }, el('div', { className: 'scene-save' }, name, save, cancel), uiRow('Include fader, pan, name and color', '', looks));
  const more = uiMenu({ ariaLabel: `Input ${n} more`, title: 'Presets, reset' }, [
    ...(ok.length ? [['Load preset'] as [string]] : []), // none yet: the menu starts at Save as preset…
    ...ok.map((p): [string, () => void, object] => [p.name, () => loadPreset(input, n, p).catch((e) => sceneSay(e.message)), { icon: 'sliders-vertical' }]), // read as "<name>, Load preset"
    [],
    [
      'Save as preset…',
      () => {
        form.hidden = false;
        name.select();
      },
      { icon: 'bookmark' }
    ],
    ['Manage presets…', () => (away(), $('scenes-open').click()), { icon: 'list' }],
    ['Reset strip', () => (away(), resetStrip(input, n)), { icon: 'repeat' }]
  ]);
  // a dialog (Scenes, ask) closes the settings: close them first, so the dialog gives focus back to the strip's opener
  const away = () => {
    set.pop.hidePopover();
    set.pop.openers.find((o) => o.checkVisibility())?.focus();
  };
  set.pop.querySelector('.pop-close')?.before(more);
  set.pop.append(form);
}
// Reset strip: its processing back to a new strip's, the fader at 0 dB and the pan centred; its source, name and color
// stay. A Low latency strip gets a new, empty rack (the old one's effects and their settings go, so it asks first)
function resetStrip(input: Input, n: number) {
  if (sceneTaking() && input.type) return sceneSay('Stop the take first.');
  const strip = { ...(input.type && { type: 'guitar', key: input.key }), ...(input.vocal && { vocal: true }), gain: 1 };
  const go = () =>
    sceneOnce(async () => {
      const onto = presetOnto(input, { strip }, () => crypto.randomUUID());
      if (!onto) return; // an app strip: nothing to reset
      const next = onto.input,
        old = input.type && input.key;
      await changeInputs(() => {
        for (const k of Object.keys(input)) delete input[k];
        Object.assign(input, next); // the same object, as loadPreset
        if (old && rtc.nativeOk) window.pingFloyd.native.call('forget', { key: old }).catch(() => {});
      });
      sceneSay(`Input ${n} reset.`);
    });
  if (input.type) ask(`Reset input ${n}? Its effects and their settings are removed.`, 'Reset', go);
  else go();
}
async function savePreset(input: Input, name: string, looks: boolean) {
  const list = savedPresets();
  if (list.length >= PRESETS_MAX) throw new Error(`${PRESETS_MAX} presets at most: delete one in Scenes first.`);
  const p = { id: crypto.randomUUID(), name: name.trim().slice(0, 40) || 'Preset', at: Date.now(), strip: presetFrom(input, looks) };
  keepPresets([...list, p]); // throws when there's no room
  try {
    await saveRacks(p.id, p.strip.key ? [p.strip.key] : []);
  } catch (e) {
    keepPresets(list);
    throw e;
  }
  renderMixer();
  sceneSay(`Saved preset "${p.name}".`);
}
const loadPreset = (input: Input, n: number, p: Preset | undefined) =>
  sceneOnce(async () => {
    if (!p) return;
    if (sceneTaking() && input.type) return sceneSay('Stop the take first.');
    const onto = presetOnto(input, p, () => crypto.randomUUID());
    if (!onto) return; // Load offers only the presets that fit (presetFits)
    const { input: next, racks } = onto;
    const loaded = await loadRacks(p.id, racks);
    const kept = racks.length && !loaded.length; // its plug-ins are on another computer: the strip keeps its own rack
    if (kept) next.key = input.key;
    const old = input.key !== next.key && input.key;
    await changeInputs(() => {
      for (const k of Object.keys(input)) delete input[k];
      Object.assign(input, next); // the same object: the open popover and the jam room's arms still point at it
      if (old && rtc.nativeOk) window.pingFloyd.native.call('forget', { key: old }).catch(() => {});
    });
    sceneSay(`Loaded "${p.name}" onto input ${n}.${kept ? ' Its plug-in settings are on the computer that saved it.' : ''}`);
  });

// The Scenes dialog (the master strip's Scenes lamp): the scenes (click loads), Save current as scene, and every strip
// preset; ⋯ on a row for Rename and Delete
function renderScenes() {
  const row = <T extends Scene | Preset>(item: T, kind: 'scene' | 'preset', sub: string, onLoad?: (id: string) => Promise<unknown>) => {
    const what = kind === 'scene' ? 'scene' : 'preset';
    const main = onLoad
      ? el('button', { type: 'button', className: 'preset', title: `Load ${item.name}` }, el('b', { textContent: item.name }), el('small', { textContent: sub }))
      : el('div', { className: 'preset' }, el('b', { textContent: item.name }), el('small', { textContent: sub }));
    if (onLoad) main.onclick = () => onLoad(item.id).catch((e: Error) => sceneSay(e.message));
    const more = el('button', { type: 'button', className: 'lamp-help', textContent: '⋯', ariaLabel: `More for ${what} ${item.name}`, title: 'Rename or delete', ariaExpanded: 'false' });
    const ren = el('button', { type: 'button', className: 'secondary', textContent: 'Rename', ariaLabel: `Rename ${what} ${item.name}` });
    const del = el('button', { type: 'button', className: 'danger', textContent: 'Delete', ariaLabel: `Delete ${what} ${item.name}` });
    const tools = el('div', { className: 'scene-tools', hidden: true }, ren, del);
    more.onclick = () => {
      tools.hidden = !tools.hidden;
      more.ariaExpanded = !tools.hidden;
    };
    const edit = (change: <L extends { id: string; name: string }>(l: L[]) => L[]) => {
      if (kind === 'scene') keepScenes(change(savedScenes()));
      else keepPresets(change(savedPresets()));
      renderScenes();
      renderMixer();
    };
    const back = (name: string) => [...$('scenes-dialog').querySelectorAll('.lamp-help')].find((b) => b.ariaLabel === `More for ${what} ${name}`)?.focus(); // focus on the row again
    ren.onclick = () => {
      const box = el('input', { value: item.name, maxLength: 40, ariaLabel: `New name for ${what} ${item.name}` });
      box.onkeydown = (e: KeyboardEvent) => {
        if (e.key === 'Escape') {
          e.preventDefault();
          e.stopPropagation();
          renderScenes();
          back(item.name);
        } // not the dialog's: just this edit
        if (e.key !== 'Enter') return;
        e.preventDefault();
        const name = box.value.trim().slice(0, 40);
        if (name) {
          edit((l) => l.map((x) => (x.id === item.id ? { ...x, name } : x)));
          back(name);
        }
      };
      main.replaceWith(box);
      box.focus();
      box.select();
    };
    del.onclick = async () => {
      if (!(await askYes(`Delete the ${what} "${item.name}"?`, 'Delete'))) return;
      edit((l) => l.filter((x) => x.id !== item.id));
      localStorage.presetsGone = JSON.stringify([item.id, ...goneFrom(localStorage.presetsGone)].slice(0, GONE_MAX)); // a sync won't bring it back
      if (rtc.nativeOk) presetCall({ do: 'drop', id: item.id }).catch(() => {});
      $('scene-name').focus();
    };
    return el('li', {}, el('div', { className: 'preset-row' }, main, more), tools);
  };
  const count = (s: Scene) => `${s.inputs.length} input${s.inputs.length > 1 ? 's' : ''}`;
  $('scene-list').replaceChildren(...savedScenes().map((s) => row(s, 'scene', count(s), loadScene)));
  $('scene-none').hidden = !!$('scene-list').childElementCount;
  $('preset-list').replaceChildren(...savedPresets().map((p) => row(p, 'preset', lowOf(p) ? 'Low latency input' : 'Input with Low latency off')));
  $('preset-none').hidden = !!$('preset-list').childElementCount;
  const full = typeof acct === 'object' && (acct.full.has('scenes') || acct.full.has('stripPresets'));
  $('scenes-where').textContent =
    `${full ? `Not synced (account full): kept ${desktop ? 'on this computer' : 'in this browser'}.` : localStorage.account ? 'Signed in: they follow your account to your other devices.' : `Kept ${desktop ? 'on this computer' : 'in this browser'}.`}${rtc.nativeOk ? ' Plug-in settings stay on this computer.' : ''}`;
}
$('scenes-open').onclick = () => {
  renderScenes();
  $('scenes-status').textContent = '';
  $('scenes-dialog').showModal();
};
$('scene-save').onclick = () => saveScene().then(renderScenes, (e) => sceneSay(e.message));
$('scene-name').onkeydown = (e: KeyboardEvent) => {
  if (e.key === 'Enter') {
    e.preventDefault();
    $('scene-save').click();
  }
}; // not the form's submit (it closes)

export { presetSettings, scene, savedScenes, savedPresets, loadScene }; // all but presetSettings: the e2e's
