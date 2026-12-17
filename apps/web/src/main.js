import { mount } from 'svelte';
import App from './App.svelte';
import { start } from './core.svelte.js';
import './style.css';

const target = document.getElementById('app');
target.replaceChildren();
mount(App, { target });
start();
