// Spike (locked-stream-spike): a Worker that splits one N-channel received track into stereo pairs, off the page's
// main thread. The page transfers a MediaStreamTrackProcessor's readable and one MediaStreamTrackGenerator writable
// per pair; every pair is cut from the same AudioData, so the pairs stay sample-locked.
onmessage = async ({ data: { readable, writables } }) => {
  const rd = readable.getReader(), ws = writables.map((w) => w.getWriter());
  let frames = 0;
  for (;;) {
    const { value: a, done } = await rd.read();
    if (done) return;
    const F = a.numberOfFrames;
    ws.forEach((w, k) => {
      const buf = new Float32Array(2 * F);
      for (let j = 0; j < 2; j++) if (2 * k + j < a.numberOfChannels) a.copyTo(buf.subarray(j * F, (j + 1) * F), { planeIndex: 2 * k + j, format: 'f32-planar' });
      w.write(new AudioData({ format: 'f32-planar', sampleRate: a.sampleRate, numberOfFrames: F, numberOfChannels: 2, timestamp: a.timestamp, data: buf }));
    });
    if (++frames % 100 === 0) postMessage({ frames, ch: a.numberOfChannels });
    a.close();
  }
};
