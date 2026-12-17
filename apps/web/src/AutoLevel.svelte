<script>
  // The auto level's timer (20 times a second while it is on, in a call and unmuted): reads the mic's level, rides the gain.
  import { mixer, micRms, setRider, me, myVoice } from './core.svelte.js';
  import { ride } from './autolevel.js';

  $effect(() => {
    if (!mixer.auto || !myVoice()) return;
    let last = performance.now();
    let power = 0; // a quarter second's smoothing of the level's power
    const t = setInterval(() => {
      const now = performance.now();
      const dt = (now - last) / 1000;
      last = now;
      if (me()?.muted) return; // nothing is said: it holds
      const rms = micRms();
      power = power * 0.8 + rms * rms * 0.2;
      // the meter reads after the gain: take it back out
      const applied = mixer.rider || 0.05;
      const inDb = power > 0 ? 10 * Math.log10(power) - applied : -Infinity;
      setRider(ride(mixer.rider, inDb, dt));
    }, 50);
    return () => clearInterval(t);
  });
</script>
