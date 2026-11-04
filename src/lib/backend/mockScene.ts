// Generated stand-ins for photos in the in-browser mock: a small SVG landscape per shot,
// coloured by the time of day it was "taken", with the file name in the corner. These are
// image content, so they use literal colours rather than the UI tokens.

export interface SceneOptions {
  /** Base name drawn on the image, e.g. "R0000123". */
  label: string;
  seed: number;
  /** Capture hour 0..23, picks the light. */
  hour: number;
  portrait: boolean;
  /** Pixel size the SVG reports (naturalWidth / naturalHeight). */
  width: number;
  height: number;
  video?: boolean;
}

/** Small deterministic PRNG (mulberry32). */
export function prng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** FNV-1a string hash, for seeding scenes from names. */
export function hashString(s: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}

type Light = { skyTop: [number, number, number]; skyBottom: [number, number, number]; sun: [number, number, number]; night: boolean };

function lightFor(hour: number, shift: number): Light {
  const h = (n: number) => (n + shift + 360) % 360;
  if (hour < 5 || hour >= 21) {
    return { skyTop: [h(228), 55, 12], skyBottom: [h(232), 45, 28], sun: [48, 30, 88], night: true };
  }
  if (hour < 8) return { skyTop: [h(210), 45, 62], skyBottom: [h(24), 85, 78], sun: [36, 95, 72], night: false };
  if (hour < 16) return { skyTop: [h(208), 70, 52], skyBottom: [h(198), 70, 84], sun: [50, 100, 92], night: false };
  if (hour < 19) return { skyTop: [h(262), 40, 42], skyBottom: [h(28), 92, 64], sun: [32, 100, 66], night: false };
  return { skyTop: [h(250), 45, 24], skyBottom: [h(12), 70, 48], sun: [18, 90, 60], night: false };
}

const hsl = ([h, s, l]: [number, number, number], dl = 0) =>
  `hsl(${Math.round(h)}, ${Math.round(s)}%, ${Math.max(0, Math.min(100, Math.round(l + dl)))}%)`;

function ridge(rand: () => number, w: number, base: number, amp: number, steps: number): string {
  const pts: string[] = [`M0 ${base.toFixed(1)}`];
  for (let i = 1; i <= steps; i++) {
    const x = (w * i) / steps;
    const y = base - amp * (0.35 + 0.65 * rand());
    pts.push(`L${x.toFixed(1)} ${y.toFixed(1)}`);
  }
  return pts.join(" ");
}

/** The scene as SVG markup. */
export function sceneSvg(o: SceneOptions): string {
  const rand = prng(o.seed);
  const W = o.portrait ? 200 : 300;
  const H = o.portrait ? 300 : 200;
  const shift = Math.floor(rand() * 50) - 25;
  const light = lightFor(o.hour, shift);
  const kind = Math.floor(rand() * 4); // 0 city, 1 coast, 2 hills, 3 park
  const horizon = H * (0.52 + rand() * 0.16);
  const parts: string[] = [];
  const id = `s${o.seed.toString(36)}`;

  parts.push(
    `<defs><linearGradient id="${id}k" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${hsl(light.skyTop)}"/><stop offset="1" stop-color="${hsl(light.skyBottom)}"/></linearGradient>` +
      `<linearGradient id="${id}w" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${hsl(light.skyBottom, -18)}"/><stop offset="1" stop-color="${hsl(light.skyTop, -22)}"/></linearGradient></defs>`,
  );
  parts.push(`<rect width="${W}" height="${H}" fill="url(#${id}k)"/>`);

  // Sun or moon.
  const sx = W * (0.15 + rand() * 0.7);
  const sy = horizon * (0.25 + rand() * 0.45);
  const sr = Math.min(W, H) * (light.night ? 0.045 : 0.07 + rand() * 0.04);
  parts.push(`<circle cx="${sx.toFixed(1)}" cy="${sy.toFixed(1)}" r="${sr.toFixed(1)}" fill="${hsl(light.sun)}" opacity="0.92"/>`);
  if (light.night) {
    for (let i = 0; i < 26; i++) {
      parts.push(
        `<circle cx="${(rand() * W).toFixed(1)}" cy="${(rand() * horizon * 0.8).toFixed(1)}" r="${(0.4 + rand() * 0.7).toFixed(2)}" fill="#fff" opacity="${(0.4 + rand() * 0.5).toFixed(2)}"/>`,
      );
    }
  }

  // Distant ridge for every scene.
  parts.push(`<path d="${ridge(rand, W, horizon, H * 0.12, 9)} L${W} ${H} L0 ${H}Z" fill="${hsl(light.skyTop, -14)}" opacity="0.75"/>`);

  if (kind === 1) {
    // Coast: sea with glints and a beach.
    parts.push(`<rect y="${horizon.toFixed(1)}" width="${W}" height="${(H - horizon).toFixed(1)}" fill="url(#${id}w)"/>`);
    for (let i = 0; i < 14; i++) {
      const y = horizon + 4 + rand() * (H - horizon) * 0.7;
      const x = sx - 30 + rand() * 60;
      parts.push(
        `<rect x="${x.toFixed(1)}" y="${y.toFixed(1)}" width="${(6 + rand() * 18).toFixed(1)}" height="1.2" fill="${hsl(light.sun, 8)}" opacity="0.55"/>`,
      );
    }
    const beach = H * (0.82 + rand() * 0.08);
    parts.push(`<path d="M0 ${beach.toFixed(1)} Q${(W * 0.5).toFixed(1)} ${(beach - 14).toFixed(1)} ${W} ${(beach + 6).toFixed(1)} L${W} ${H} L0 ${H}Z" fill="hsl(38, 45%, ${light.night ? 18 : 62}%)"/>`);
  } else if (kind === 0) {
    // City: a row of buildings with windows.
    let x = -4;
    while (x < W) {
      const bw = 14 + rand() * 30;
      const bh = H * (0.18 + rand() * 0.42);
      const top = horizon + H * 0.12 - bh;
      const shade = -26 - rand() * 18;
      parts.push(`<rect x="${x.toFixed(1)}" y="${top.toFixed(1)}" width="${bw.toFixed(1)}" height="${(H - top).toFixed(1)}" fill="${hsl(light.skyTop, shade)}"/>`);
      for (let wy = top + 5; wy < H - 6; wy += 8) {
        for (let wx = x + 3; wx < x + bw - 4; wx += 6) {
          if (rand() < (light.night ? 0.45 : 0.18)) {
            parts.push(
              `<rect x="${wx.toFixed(1)}" y="${wy.toFixed(1)}" width="2.6" height="3.4" fill="${light.night ? "hsl(44, 95%, 70%)" : hsl(light.skyBottom, 6)}" opacity="${light.night ? 0.9 : 0.55}"/>`,
            );
          }
        }
      }
      x += bw + 1 + rand() * 3;
    }
    parts.push(`<rect y="${(H * 0.9).toFixed(1)}" width="${W}" height="${(H * 0.1).toFixed(1)}" fill="${hsl(light.skyTop, -34)}"/>`);
  } else {
    // Hills or park: layered ridges, then trees in the park.
    for (let layer = 0; layer < 3; layer++) {
      const base = horizon + (H - horizon) * (0.2 + layer * 0.3);
      const hue: [number, number, number] =
        kind === 3 ? [100 + shift + layer * 8, 38, (light.night ? 12 : 38) - layer * 7] : [28 + shift, 30, (light.night ? 14 : 44) - layer * 9];
      parts.push(`<path d="${ridge(rand, W, base, H * 0.1, 7)} L${W} ${H} L0 ${H}Z" fill="${hsl(hue)}"/>`);
    }
    if (kind === 3) {
      for (let i = 0; i < 7; i++) {
        const tx = rand() * W;
        const ty = horizon + (H - horizon) * (0.45 + rand() * 0.45);
        const tr = 6 + rand() * 12;
        parts.push(`<rect x="${(tx - 1).toFixed(1)}" y="${ty.toFixed(1)}" width="2.2" height="${(tr * 1.1).toFixed(1)}" fill="hsl(28, 30%, 20%)"/>`);
        parts.push(`<circle cx="${tx.toFixed(1)}" cy="${ty.toFixed(1)}" r="${tr.toFixed(1)}" fill="${hsl([110 + shift, 40, light.night ? 14 : 30 + rand() * 10])}"/>`);
      }
    }
  }

  if (o.video) {
    const cx = W / 2;
    const cy = H / 2;
    const r = Math.min(W, H) * 0.13;
    parts.push(`<circle cx="${cx}" cy="${cy}" r="${r.toFixed(1)}" fill="#000" opacity="0.45"/>`);
    parts.push(`<path d="M${(cx - r * 0.32).toFixed(1)} ${(cy - r * 0.45).toFixed(1)} L${(cx + r * 0.5).toFixed(1)} ${cy} L${(cx - r * 0.32).toFixed(1)} ${(cy + r * 0.45).toFixed(1)}Z" fill="#fff"/>`);
  }

  // File name, like a contact-sheet frame number.
  const fs = Math.min(W, H) * 0.075;
  parts.push(
    `<text x="${(fs * 0.8).toFixed(1)}" y="${(H - fs * 0.8).toFixed(1)}" font-family="-apple-system, Helvetica, Arial, sans-serif" font-size="${fs.toFixed(1)}" font-weight="600" fill="#fff" fill-opacity="0.85" stroke="#000" stroke-opacity="0.25" stroke-width="0.6" paint-order="stroke">${escapeXml(o.label)}</text>`,
  );

  return `<svg xmlns="http://www.w3.org/2000/svg" width="${o.width}" height="${o.height}" viewBox="0 0 ${W} ${H}">${parts.join("")}</svg>`;
}

function escapeXml(s: string): string {
  return s.replace(/[<>&"']/g, (c) => ({ "<": "&lt;", ">": "&gt;", "&": "&amp;", '"': "&quot;", "'": "&apos;" })[c] ?? c);
}

export function svgDataUrl(svg: string): string {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}
