import { defineConfig, type CSSOptions, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

const host = process.env.TAURI_DEV_HOST;

// PostCSS's plugin type, as Vite's options name it (PostCSS itself comes
// with Vite).
type PostcssOptions = Exclude<NonNullable<CSSOptions['postcss']>, string>;
type PostcssPlugin = Extract<
  NonNullable<PostcssOptions['plugins']>[number],
  { postcssPlugin: string }
>;

/**
 * Hover styles only where something hovers. A touch screen reports a hover
 * on whatever was tapped last and keeps it, so a tapped button stayed lit
 * like a link in a web page. Rules with `:hover` move into
 * `@media (hover: hover)`; with a mouse nothing changes. On touch screens
 * the same look shows while a finger presses (`:active`), without the
 * lifts and moves, as a press does in other apps. A rule right after a
 * comment that reads keep-hover stays as it is.
 */
const hoverOnly: PostcssPlugin = {
  postcssPlugin: 'hover-only',
  Once(root, helpers) {
    root.walkRules((rule) => {
      if (!rule.selector.includes(':hover')) return;
      const before = rule.prev();
      if (before?.type === 'comment' && before.text === 'keep-hover') return;
      type Parent = { type: string; params?: string; parent?: unknown } | undefined;
      for (let p: Parent = rule.parent; p; p = p.parent as Parent) {
        if (p.type === 'atrule' && /\(\s*hover\s*:\s*hover\s*\)/.test(p.params ?? '')) return;
      }
      const hovering = rule.selectors.filter((s) => s.includes(':hover'));
      const rest = rule.selectors.filter((s) => !s.includes(':hover'));
      const media = new helpers.AtRule({ name: 'media', params: '(hover: hover)' });
      media.append(rule.clone({ selectors: hovering }));
      const pressed = rule.clone({
        selectors: hovering.map((s) => s.replace(/:hover/g, ':active')),
      });
      pressed.walkDecls((d) => {
        if (/^(transform|translate|scale|rotate)$/.test(d.prop)) d.remove();
      });
      if (pressed.nodes.length) {
        const touch = new helpers.AtRule({ name: 'media', params: '(hover: none)' });
        touch.append(pressed);
        rule.after(touch);
      }
      rule.after(media);
      if (rest.length) rule.selectors = rest;
      else rule.remove();
    });
  },
};

/**
 * A Linux can be without a font for Japanese, Korean and Chinese, and names in
 * them were empty boxes there; so too for Thai, Arabic, Hebrew and Devanagari.
 * Every other system has its own, so only the Linux app carries them (4.1 MB).
 */
const cjkFont: Plugin = {
  name: 'cjk-font',
  enforce: 'pre',
  transform(code, id) {
    const linux = (process.env.TAURI_ENV_PLATFORM ?? process.platform) === 'linux';
    if (linux && id.replaceAll('\\', '/').endsWith('/src/app.css'))
      return `@import './ui/styles/cjk.css';\n${code}`;
  },
};

// Tauri loads the dev server on a fixed port and the built files from dist/.
export default defineConfig({
  plugins: [svelte(), cjkFont],
  css: { postcss: { plugins: [hoverOnly] } },
  clearScreen: false,
  server: {
    port: Number(process.env.UI_PORT ?? 1420),
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: 'ws', host, port: 1421 } : undefined,
    watch: { ignored: ['**/src-tauri/**'] },
  },
  envPrefix: ['VITE_', 'TAURI_ENV_'],
  build: {
    target: process.env.TAURI_ENV_PLATFORM === 'windows' ? 'chrome111' : 'safari15',
    minify: !process.env.TAURI_ENV_DEBUG,
    sourcemap: !!process.env.TAURI_ENV_DEBUG,
    chunkSizeWarningLimit: 900,
  },
});
