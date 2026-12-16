// ---------- the jam room's lazy part (#505): the song view, its timeline, transport, takes, bounces, export and notes,
// loaded the first time a song opens (jam.ts loadRoom: one more request then, none at the page's first load). The
// chain below keeps the files' order; jam.ts (the state, the list, the room's messages) is in boot.js and loaded first.
import './jam-notes.js';
import * as jamSong from './jam-song.js';
import * as jamAudio from './jam-audio.js';
import * as jamTake from './jam-take.js';
import * as jamBounce from './jam-bounce.js';
import * as jamTimeline from './jam-timeline.js';
import * as jamRows from './jam-rows.js';
import * as jamRacks from './jam-racks.js';
import * as jamRegions from './jam-regions.js';
import * as jamWaves from './jam-waves.js';
import * as jamRuler from './jam-ruler.js';
import * as jamPlay from './jam-play.js';
import * as jamExport from './jam-export.js';
import * as jamNotes from './jam-notes.js';
// the e2e reads and stubs their names (scripts/e2e-lib.js PAGE_SCOPE): boot.js's list, now that they're here
(globalThis as any).pfModules?.push(jamSong, jamAudio, jamTake, jamBounce, jamTimeline, jamRows, jamRacks, jamRegions, jamWaves, jamRuler, jamPlay, jamExport, jamNotes);
// what the rest of the page calls once a song was opened (jam.ts room)
export { showSong, showSongAt, closeSongView, songChanged } from './jam-song.js';
export { paintMove } from './jam-audio.js';
export { paintPending, retapRec } from './jam-take.js';
export { renderSong, paintTransfers, editDone, paintRacks, paintLock } from './jam-timeline.js';
export { paintTransport, gotJamEngine, recMute, jamPlaying, ctxOf, playFrom, paintLoop, play, stopPlayback } from './jam-play.js';
