// Take sync's Worker (jam-sync.js), one per browser take, so finding the song never runs on the page's thread or the
// audio thread. It is never in the take file's write path: a failure here loses no take. Messages, in order:
//  { bytes, channels }: a copy of each chunk as recorded (jam-rec.js's 24-bit, interleaved); keeps its windows only
//  'windows': answered { windows: [{ at, length }] }, each window's take frames (48 kHz): render the song for each
//  { find: [{ at, x }] }: window i's reference, the mix in mono at 48 kHz (click and count-in included) from song
//    sample `at`, longer than its window by the search range on each side: answered { found } (findSong's, or null)
/* global SyncTake, SYNC_WINDOW, decimate, findSong */
importScripts('jam-sync.js');
const syncTake = new SyncTake();
onmessage = ({ data }) => {
  if (data === 'windows') postMessage({ windows: syncTake.windows.map((w) => ({ at: w.at, length: SYNC_WINDOW })) });
  else if (data.find)
    postMessage({
      found: findSong(
        syncTake.windows,
        data.find.map((r) => ({ at: r.at, x: decimate(r.x) }))
      )
    });
  else if (data.bytes) syncTake.add(data.bytes, data.channels);
};
