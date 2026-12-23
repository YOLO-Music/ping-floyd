// The room with baby talk on: `node tools/side-by-side/side.mjs tools/side-by-side/baby.mjs`.
export default {
  async room({ robin, sam, jo }, sleep, say) {
    await say(jo, 'I can bring the small amp too, it fits in the car');
    await sleep(200);
    robin.send({ t: 'admin', do: 'babytalk', on: true }); // Robin joined first: the admin
    await sleep(500);
    // said without `say`: the room rewrites it, so its copy never reads as sent
    sam.send({ t: 'chat', channel: 'general', text: 'really good practice tonight, the little riff is lovely' });
    await sleep(500);
    robin.send({ t: 'chat', channel: 'general', text: 'Rehearsal moved to eight, please bring the new strings' });
    await sleep(500);
  }
};
