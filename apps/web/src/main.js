import { mount } from 'svelte';
import App from './App.svelte';
import { start } from './core.svelte.js';
import './style.css';
import './controls.css';
import './appearance.js';

const target = document.getElementById('app');
target.replaceChildren();
mount(App, { target });
start();
