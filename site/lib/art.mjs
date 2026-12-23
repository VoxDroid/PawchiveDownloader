// Draws the app's own hand-drawn icons and waving cat for the website, with
// the same code the app uses (src/ui/looks), so the site and the app match.
import { createServer } from 'vite';

let looksModule;
let iconsModule;
let server;

async function load() {
  if (looksModule) return looksModule;
  server = await createServer({
    configFile: false,
    logLevel: 'silent',
    server: { middlewareMode: true, hmr: false },
    appType: 'custom',
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  looksModule = await server.ssrLoadModule('/src/ui/looks/looks.ts');
  iconsModule = await server.ssrLoadModule('/src/ui/icons.ts');
  return looksModule;
}

const attr = (layer) =>
  [
    `d="${layer.d}"`,
    `style="fill:${layer.fill ?? 'none'};${layer.stroke ? `stroke:${layer.stroke};` : ''}${
      layer.width ? `stroke-width:${layer.width};` : ''
    }${layer.opacity != null ? `opacity:${layer.opacity};` : ''}"`,
  ].join(' ');

/** An icon in one look, as an inline SVG string (32 box). */
export async function icon(name, look = 'standard', cls = 'ic') {
  const m = await load();
  if (look === 'standard') {
    const { t, s, f, w = 2.6 } = iconsModule.ICONS[name];
    return `<svg class="${cls} plain" viewBox="0 0 32 32" aria-hidden="true" focusable="false">${
      t ? `<path d="${t}" style="opacity:.24"/>` : ''
    }${s ? `<path d="${s}" style="fill:none;stroke:currentColor;stroke-width:${w}"/>` : ''}${
      f ? `<path fill-rule="evenodd" d="${f}"/>` : ''
    }</svg>`;
  }
  const layers = m.iconSketch(name, look);
  return `<svg class="${cls}" viewBox="-3 -3 38 38" fill-rule="evenodd" aria-hidden="true" focusable="false" stroke-linecap="round" stroke-linejoin="round">${layers
    .map((l) => `<path ${attr(l)}/>`)
    .join('')}</svg>`;
}

/** The waving cat in one look; the standard one borrows Night ink's lines, as the app does. */
export async function mascot(look = 'standard', cls = 'mascot') {
  const m = await load();
  const [x, y, w, h] = m.MASCOT_BOX;
  const layers = m.mascotSketch(look === 'standard' ? 'ink' : look);
  return `<svg class="${cls}" viewBox="${x} ${y} ${w} ${h}" aria-hidden="true" focusable="false" stroke-linecap="round" stroke-linejoin="round">${layers
    .map((l) => `<path ${attr(l)}/>`)
    .join('')}</svg>`;
}

export async function looks() {
  return (await load()).LOOK_INFO;
}

export async function done() {
  if (server) await server.close();
}
