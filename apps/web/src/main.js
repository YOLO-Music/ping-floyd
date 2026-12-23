import { mount } from 'svelte';
import App from './App.svelte';
import { start } from './core.svelte.js';
import { watchForCrash } from './crash.js';
import '../../../renderer/tokens.css'; // today's tokens: every theme, spacing, radii, type, shadows, motion
import '../../../renderer/menu.css'; // today's menu tokens (--menu-*)
import './style.css';
// today's scrollbars (slim and dark), except on a Mac, whose own hide themselves (sdp.ts)
document.documentElement.classList.toggle('mac', /Mac|iPhone|iPad/.test(navigator.userAgent));
import './ui/controls.css';
import './effects.css';

watchForCrash();
const target = document.getElementById('app');
target.replaceChildren();
mount(App, { target });
start();
