import { mount } from 'svelte';
import App from './App.svelte';
import { start } from './core.svelte.js';
import { watchForCrash } from './crash.js';
import './style.css';
import './controls.css';
import './appearance.js';

watchForCrash();
const target = document.getElementById('app');
target.replaceChildren();
mount(App, { target });
start();
