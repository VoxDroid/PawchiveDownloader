import './app.css';
import { mount } from 'svelte';
import App from './App.svelte';
import { api } from './lib/api';
import { feelNative } from './lib/native';

const target = document.getElementById('app');
if (!target) throw new Error('Missing #app');

// The window starts hidden so it never flashes white; show it once the
// fonts are in and the first frame is painted.
void document.fonts.ready.then(() => {
  requestAnimationFrame(() =>
    requestAnimationFrame(() => void api.uiReady().catch(() => undefined)),
  );
});

feelNative(window);

export default mount(App, { target });
