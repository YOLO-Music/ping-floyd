<script>
  // The room effects overlay: decorative (aria-hidden), never takes a tap, gone after a few seconds.
  import { fx } from './effects.svelte.js';
  const COUNT = { rain: 14, float: 10, burst: 14, sweep: 3, shake: 1, flash: 1, stamp: 1, walk: 3 };
  const bits = (s) => Array.from({ length: s.still ? 1 : COUNT[s.style] }, (_, i) => ({ e: s.emoji[i % s.emoji.length], x: ((i * 37 + s.id * 11) % 90) + 5, d: (i % 7) * 0.15 }));
</script>

<div class="fx" aria-hidden="true">
  {#each fx.shown as s (s.id)}
    <div class={`layer ${s.still ? 'still' : s.style}`}>
      {#each bits(s) as b, i (i)}<span style:--x={`${b.x}%`} style:--d={`${b.d}s`} style:--i={i}>{b.e}</span>{/each}
      {#if s.text}<b class="banner">{s.text}</b>{/if}
    </div>
  {/each}
</div>

<style>
  .fx { position: fixed; inset: 0; pointer-events: none; overflow: hidden; z-index: 60; }
  .layer { position: absolute; inset: 0; font-size: 36px; }
  .layer span { position: absolute; left: var(--x); animation-delay: var(--d); animation-fill-mode: both; animation-duration: 3.5s; animation-timing-function: ease-in; }
  .banner { position: absolute; top: 40%; width: 100%; text-align: center; font-size: 28px; text-shadow: 0 2px 8px #000; }
  .rain span { top: -10%; animation-name: fall; }
  .float span { bottom: -10%; animation-name: rise; }
  .burst span { left: 50%; top: 50%; animation-name: pop; animation-timing-function: ease-out; transform: rotate(calc(var(--i) * 26deg)); }
  .sweep span { top: calc(20% + var(--i) * 20%); left: -10%; animation-name: across; animation-timing-function: linear; }
  .walk span { bottom: 4%; left: -10%; animation-name: across; animation-timing-function: linear; }
  .stamp span, .still span { left: 50%; top: 40%; font-size: 96px; transform: translateX(-50%); animation-name: fade; animation-duration: 2s; animation-timing-function: ease-out; }
  .flash { background: rgba(255, 255, 255, 0.5); animation: fade 1s ease-out both; }
  .flash span { left: 50%; top: 40%; font-size: 96px; }
  .shake { animation: wobble 0.6s linear 3; }
  .shake span { left: 50%; top: 40%; font-size: 80px; }
  @keyframes fall { from { transform: translateY(0); opacity: 1; } to { transform: translateY(120vh); opacity: 0.8; } }
  @keyframes rise { from { transform: translateY(0); opacity: 1; } to { transform: translateY(-120vh); opacity: 0; } }
  @keyframes pop { from { transform: translate(0, 0) scale(0.3); opacity: 1; } to { transform: translate(calc(cos(calc(var(--i) * 26deg)) * 40vw), calc(sin(calc(var(--i) * 26deg)) * 40vh)) scale(1.2); opacity: 0; } }
  @keyframes across { from { transform: translateX(0); } to { transform: translateX(120vw); } }
  @keyframes fade { 0% { opacity: 0; } 20% { opacity: 1; } 100% { opacity: 0; } }
  @keyframes wobble { 0%, 100% { transform: translate(0, 0); } 25% { transform: translate(-8px, 4px); } 75% { transform: translate(8px, -4px); } }
  @media (prefers-reduced-motion: reduce) { .layer, .layer span { animation-iteration-count: 1 !important; } }
</style>
