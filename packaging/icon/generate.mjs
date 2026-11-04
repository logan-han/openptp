#!/usr/bin/env node
// Builds the OpenPTP app icon SVGs in this folder from one set of parameters:
//
//   app-icon.svg                    macOS master on the Big Sur grid (824 px tile, 100 px margins)
//   app-icon-linux.svg              the same drawing with the tile at about 90% of the canvas and a
//                                   lighter shadow, as GNOME and KDE expect
//   OpenPTP.icon/Assets/camera.svg  Icon Composer layers (macOS 26 and later): the camera and the
//   OpenPTP.icon/Assets/disc.svg    disc without the tile or shadows, which Icon Composer adds
//
// The back of a brand-neutral compact camera (screen showing a photo) on a graphite tile, with a
// flat amber download disc knocked out of its lower-right corner. The tile's drop shadow is the
// only filter; every other soft edge is a gradient so resvg, browsers and Icon Composer agree.
// openptp-symbolic.svg is drawn by hand on the 16 px grid and isn't generated here.
//
// Only Node built-ins are used. scripts/generate-icons.sh runs this first, then renders the
// PNGs, icon.icns and icon.ico from the results.
//
// Usage: node packaging/icon/generate.mjs
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// ---- Geometry: pure functions that return SVG path data ----

const r2 = (v) => {
  const n = Math.round(v * 100) / 100;
  return Object.is(n, -0) ? 0 : n;
};
const rad = (d) => (d * Math.PI) / 180;
const sub = (a, b) => [a[0] - b[0], a[1] - b[1]];
const add = (a, b) => [a[0] + b[0], a[1] + b[1]];
const mul = (a, k) => [a[0] * k, a[1] * k];
const dot = (a, b) => a[0] * b[0] + a[1] * b[1];
const norm = (a) => mul(a, 1 / Math.hypot(a[0], a[1]));
const pt = (p) => `${r2(p[0])} ${r2(p[1])}`;

// Continuous-corner parameters (Figma's corner-smoothing construction): a cubic easing into a
// shortened circular arc, then a cubic easing out. s = 0.6 approximates Apple's continuous corner.
function cornerParams(R, s) {
  const p = (1 + s) * R;
  const arcMeasure = 90 * (1 - s);
  const L = Math.sin(rad(arcMeasure / 2)) * R * Math.SQRT2;
  const alpha = (90 - arcMeasure) / 2;
  const p3p4 = R * Math.tan(rad(alpha / 2));
  const beta = 45 * s;
  const c = p3p4 * Math.cos(rad(beta));
  const d = c * Math.tan(rad(beta));
  const b = (p - L - c - d) / 3;
  const a = 2 * b;
  return { a, b, c, d, p, L, R };
}

// One smoothed 90 degree corner at vertex V, travelling along uin then turning to uout.
// Returns { start, end, d } where d draws from start to V + uout * p.
function smoothCorner(V, uin, uout, R, s) {
  const { a, b, c, d, p, L } = cornerParams(R, s);
  const S = sub(V, mul(uin, p));
  const cross = uin[0] * uout[1] - uin[1] * uout[0];
  const sweep = cross > 0 ? 1 : 0;
  const c1 = add(S, mul(uin, a));
  const c2 = add(S, mul(uin, a + b));
  const e1 = add(add(S, mul(uin, a + b + c)), mul(uout, d));
  const e2 = add(add(e1, mul(uin, L)), mul(uout, L));
  const c3 = add(add(e2, mul(uin, d)), mul(uout, c));
  const c4 = add(add(e2, mul(uin, d)), mul(uout, b + c));
  const e3 = add(V, mul(uout, p));
  return {
    start: S,
    end: e3,
    d: `C${pt(c1)} ${pt(c2)} ${pt(e1)} A${r2(R)} ${r2(R)} 0 0 ${sweep} ${pt(e2)} C${pt(c3)} ${pt(c4)} ${pt(e3)}`,
  };
}

// Plain circular fillet at vertex V for any angle.
function arcCorner(V, uin, uout, r) {
  const cosT = Math.max(-1, Math.min(1, dot(mul(uin, -1), uout)));
  const theta = Math.acos(cosT);
  const t = r / Math.tan(theta / 2);
  const T1 = sub(V, mul(uin, t));
  const T2 = add(V, mul(uout, t));
  const cross = uin[0] * uout[1] - uin[1] * uout[0];
  const sweep = cross > 0 ? 1 : 0;
  return { start: T1, end: T2, d: `A${r2(r)} ${r2(r)} 0 0 ${sweep} ${pt(T2)}` };
}

// Closed polygon with rounded vertices. Each vertex: [x, y, r, s?]. When s is given and the
// corner is (close to) 90 degrees, a continuous corner is used; otherwise a circular fillet.
function roundedPoly(verts) {
  const n = verts.length;
  const corners = verts.map((v, i) => {
    const V = [v[0], v[1]];
    const P0 = verts[(i - 1 + n) % n];
    const P1 = verts[(i + 1) % n];
    const uin = norm(sub(V, [P0[0], P0[1]]));
    const uout = norm(sub([P1[0], P1[1]], V));
    const r = v[2] || 0;
    if (!r) return { start: V, end: V, d: "" };
    const right = Math.abs(dot(uin, uout)) < 1e-6;
    if (right && v[3] != null) return smoothCorner(V, uin, uout, r, v[3]);
    return arcCorner(V, uin, uout, r);
  });
  let d = `M${pt(corners[0].end)}`;
  for (let i = 1; i <= n; i++) {
    const c = corners[i % n];
    d += ` L${pt(c.start)}`;
    if (c.d) d += ` ${c.d}`;
  }
  return d + " Z";
}

// Continuous-corner rounded rectangle.
function squircle(x, y, w, h, R, s = 0.6) {
  const maxP = Math.min(w, h) / 2;
  if (R > maxP) R = maxP;
  if ((1 + s) * R > maxP) s = Math.max(0, maxP / R - 1);
  return roundedPoly([
    [x, y, R, s],
    [x + w, y, R, s],
    [x + w, y + h, R, s],
    [x, y + h, R, s],
  ]);
}

// Apple Big Sur tile: 824 square, corner 185.4, centred on 1024.
const TILE = squircle(100, 100, 824, 824, 185.4, 0.6);

// ---- Design ----

const P = {
  // Tile
  tileTop: "#3a3a40", tileBot: "#1c1c1f", tileLift: 0.06, rim: 0.16,
  tileShadow: { dy: 11, sd: 10, alpha: 0.3 },
  // Linux: the whole drawing scaled about the canvas centre, with a lighter tile shadow
  linuxScale: 1.11,
  linuxTileShadow: { dy: 5, sd: 5, alpha: 0.22 },
  // Camera body. The silhouette is the top face; the back face is the silhouette dropped by T.
  W: 576, H: 356, R: 56, T: 26,
  topA: "#f3f3f6", topB: "#dedee3",
  backA: "#d2d2d8", backB: "#a4a4ac", under: 0.14, sheen: 0.8,
  // Screen: 4:3, inset by M on the left, top and bottom of the back face.
  M: 44, bezel: 20, scrR: 27, photoR: 9, glass: 0.08,
  // The photo: rolling hills under a low sun, warm but paler than the disc so the accent stays
  // on the action
  photo: { sky: ["#ecbd80", "#fff0d8"], sun: "#ffffff", far: "#67616a", near: "#2f2e34" },
  // Top controls: short cylinders standing on the top face (depth f: 0 far edge, 1 near edge).
  ctrlF: 0.45, contact: 0.4, contactDY: 5,
  dialX: 0.3, dialW: 108, dialH: 33, shutX: 0.8, shutW: 64, shutH: 28,
  // Control wheel on the back face
  padR: 37, padDX: 0, padDY: 5, padIn: 0.42,
  // Disc
  discR: 135, ring: 20, discDX: -40, discDY: -22,
  discA: "#f5aa44", discB: "#ef9d31", arrow: "#1d1203",
  shaft: 54, head: 120, headLen: 64, arrowTop: 0.57, arrowTip: 0.52,
  // Shadows (gradients, not filters)
  camShadow: { dy: 18, blur: 30, alpha: 0.42 },
  discShadow: { dy: 10, blur: 20, alpha: 0.32 },
  // Centre of the camera + disc group's bounding box
  cx: 512, cy: 516,
};
const PH = P.photo;

// ---- Layout ----

const ctrlTop = Math.max(P.dialH, P.shutH) - P.ctrlF * P.T; // how far controls rise above y0
const rel = {
  minX: 0,
  maxX: Math.max(P.W, P.W + P.discDX + P.discR),
  minY: -ctrlTop - 6,
  maxY: Math.max(P.H, P.H + P.discDY + P.discR),
};
const x0 = r2(P.cx - (rel.minX + rel.maxX) / 2);
const y0 = r2(P.cy - (rel.minY + rel.maxY) / 2);
const x1 = r2(x0 + P.W);
const y1 = r2(y0 + P.H);
const body = squircle(x0, y0, P.W, P.H, P.R, 0.6);

// Screen
const scrH = P.H - P.T - 2 * P.M;
const scrW = (scrH * 4) / 3;
const sx = x0 + P.M;
const sy = y0 + P.T + P.M;
const screen = squircle(sx, sy, scrW, scrH, P.scrR, 0.6);
const px = sx + P.bezel;
const py = sy + P.bezel;
const pw = scrW - 2 * P.bezel;
const ph = scrH - 2 * P.bezel;
const photoRect = squircle(px, py, pw, ph, P.photoR, 0.6);
const X = (f) => r2(px + f * pw);
const Y = (f) => r2(py + f * ph);

// Rolling hills under a low sun
const scene = (() => {
  const far = `M${X(-0.02)} ${Y(0.64)} C${X(0.16)} ${Y(0.5)} ${X(0.31)} ${Y(0.47)} ${X(0.47)} ${Y(0.57)} S${X(0.8)} ${Y(0.55)} ${X(1.02)} ${Y(0.45)} L${X(1.02)} ${Y(1.02)} L${X(-0.02)} ${Y(1.02)} Z`;
  const near = `M${X(-0.02)} ${Y(0.8)} C${X(0.24)} ${Y(0.67)} ${X(0.48)} ${Y(0.71)} ${X(0.68)} ${Y(0.82)} S${X(0.9)} ${Y(0.86)} ${X(1.02)} ${Y(0.76)} L${X(1.02)} ${Y(1.02)} L${X(-0.02)} ${Y(1.02)} Z`;
  const sun = { x: X(0.7), y: Y(0.34), r: r2(pw * 0.088) };
  return `<rect x="${r2(px)}" y="${r2(py)}" width="${r2(pw)}" height="${r2(ph)}" fill="url(#sky)"/>
      <circle cx="${sun.x}" cy="${sun.y}" r="${sun.r}" fill="${PH.sun}"/>
      <path d="${far}" fill="${PH.far}"/>
      <path d="${near}" fill="${PH.near}"/>`;
})();

// Controls: short cylinders seen from slightly above, standing on the top face.
const E = 8; // ellipse half-height of a cap or base (perspective squash)
const cyl = (fx, w, h, e) => {
  const cx = x0 + fx * P.W;
  const base = y0 + P.ctrlF * P.T;
  const cap = base - h;
  const L = r2(cx - w / 2);
  const Rr = r2(cx + w / 2);
  const side = `M${L} ${r2(cap)} L${L} ${r2(base)} A${r2(w / 2)} ${e} 0 0 0 ${Rr} ${r2(base)} L${Rr} ${r2(cap)} Z`;
  return { side, cx: r2(cx), cap: r2(cap), base: r2(base), rx: r2(w / 2), e, w, h };
};
const dial = cyl(P.dialX, P.dialW, P.dialH, E);
const shut = cyl(P.shutX, P.shutW, P.shutH, E - 2);

// Disc + arrow
const D = { x: r2(x1 + P.discDX), y: r2(y1 + P.discDY), r: P.discR };
const arrowPath = (() => {
  const cx = D.x;
  const cy = D.y;
  const r = D.r;
  const sw = P.shaft / 2;
  const hw = P.head / 2;
  const top = cy - P.arrowTop * r;
  const tip = cy + P.arrowTip * r;
  const hy = tip - P.headLen;
  return roundedPoly([
    [cx - sw, top, sw * 0.98], [cx + sw, top, sw * 0.98], [cx + sw, hy, 6], [cx + hw, hy, 11],
    [cx, tip, 14], [cx - hw, hy, 11], [cx - sw, hy, 6],
  ]);
})();

// ---- Soft shadows from gradients ----

const falloff = [[0, 1], [0.15, 0.93], [0.35, 0.72], [0.5, 0.5], [0.65, 0.28], [0.85, 0.07], [1, 0]];
const f3 = (v) => Math.round(v * 1000) / 1000;
const stopList = (a) =>
  falloff.map(([o, k]) => `<stop offset="${f3(o)}" stop-color="#000" stop-opacity="${f3(a * k)}"/>`).join("");
function radialShadow(id, cx, cy, r, b, a) {
  const inner = Math.max(0, r - b) / (r + b);
  const stops = [`<stop offset="0" stop-color="#000" stop-opacity="${a}"/>`].concat(
    falloff.map(([o, k]) => `<stop offset="${f3(inner + (1 - inner) * o)}" stop-color="#000" stop-opacity="${f3(a * k)}"/>`),
  );
  return `<radialGradient id="${id}" cx="${r2(cx)}" cy="${r2(cy)}" r="${r2(r + b)}" gradientUnits="userSpaceOnUse">${stops.join("")}</radialGradient>`;
}
// Rounded-rectangle shadow as a 9-slice: solid centre, linear edges, radial corners.
function rectShadow(id, x, y, w, h, r, b, a) {
  x = Math.round(x);
  y = Math.round(y);
  w = Math.round(w);
  h = Math.round(h);
  r = Math.round(r);
  const L = x - b, T = y - b, Rr = x + w + b, B = y + h + b;
  const xi = x + r, xo = x + w - r, yi = y + r, yo = y + h - r;
  const defs = [];
  const shapes = [];
  const lg = (gid, ax, ay, bx, by) =>
    defs.push(`<linearGradient id="${gid}" x1="${ax}" y1="${ay}" x2="${bx}" y2="${by}" gradientUnits="userSpaceOnUse">${stopList(a)}</linearGradient>`);
  lg(`${id}-t`, 0, y + b, 0, y - b);
  lg(`${id}-b`, 0, y + h - b, 0, y + h + b);
  lg(`${id}-l`, x + b, 0, x - b, 0);
  lg(`${id}-r`, x + w - b, 0, x + w + b, 0);
  const rg = (gid, cx, cy) => defs.push(radialShadow(gid, cx, cy, r, b, a));
  rg(`${id}-tl`, xi, yi);
  rg(`${id}-tr`, xo, yi);
  rg(`${id}-bl`, xi, yo);
  rg(`${id}-br`, xo, yo);
  const rect = (fx, fy, fw, fh, fill) => shapes.push(`<rect x="${fx}" y="${fy}" width="${fw}" height="${fh}" fill="${fill}"/>`);
  shapes.push(`<rect x="${xi}" y="${yi}" width="${xo - xi}" height="${yo - yi}" fill="#000" fill-opacity="${a}"/>`);
  rect(xi, T, xo - xi, yi - T, `url(#${id}-t)`);
  rect(xi, yo, xo - xi, B - yo, `url(#${id}-b)`);
  rect(L, yi, xi - L, yo - yi, `url(#${id}-l)`);
  rect(xo, yi, Rr - xo, yo - yi, `url(#${id}-r)`);
  rect(L, T, xi - L, yi - T, `url(#${id}-tl)`);
  rect(xo, T, Rr - xo, yi - T, `url(#${id}-tr)`);
  rect(L, yo, xi - L, B - yo, `url(#${id}-bl)`);
  rect(xo, yo, Rr - xo, B - yo, `url(#${id}-br)`);
  return { defs: defs.join("\n    "), shapes: `<g shape-rendering="crispEdges">\n      ${shapes.join("\n      ")}\n    </g>` };
}
const cs = P.camShadow;
const ds = P.discShadow;
const camSh = rectShadow("cam-sh", x0, y0 + cs.dy, P.W, P.H, P.R, cs.blur, cs.alpha);

const lin = (id, ax, ay, bx, by, stops, units = true) =>
  `<linearGradient id="${id}" x1="${r2(ax)}" y1="${r2(ay)}" x2="${r2(bx)}" y2="${r2(by)}"${units ? ' gradientUnits="userSpaceOnUse"' : ""}>${stops
    .map(([o, c, a = 1]) => `<stop offset="${o}" stop-color="${c}"${a !== 1 ? ` stop-opacity="${f3(a)}"` : ""}/>`)
    .join("")}</linearGradient>`;
const vlin = (id, ya, yb, stops) => lin(id, 0, ya, 0, yb, stops);

// Knockout: everything except a circle around the disc (even-odd).
const KR = D.r + P.ring;
const knock = `M0 0 H1024 V1024 H0 Z M${r2(D.x - KR)} ${D.y} A${KR} ${KR} 0 1 0 ${r2(D.x + KR)} ${D.y} A${KR} ${KR} 0 1 0 ${r2(D.x - KR)} ${D.y} Z`;

// Round control on the back face, centred in the column right of the screen, near the top.
const colCx = (sx + scrW + x1) / 2;
const pad = { x: r2(colCx + P.padDX), y: r2(sy + P.padR + P.padDY), r: P.padR };

const controls = (c, cid) => `<path d="${c.side}" fill="url(#${cid}-side)"/>
      <ellipse cx="${c.cx}" cy="${c.cap}" rx="${c.rx}" ry="${c.e}" fill="url(#ctrl-cap)"/>
      <ellipse cx="${c.cx}" cy="${c.cap}" rx="${r2(c.rx - 1.5)}" ry="${r2(c.e - 1)}" fill="none" stroke="#fff" stroke-opacity="0.55" stroke-width="2"/>`;
// Contact shadow: a soft ellipse just below each control's base, so a crescent shows on the top face.
const ctrlContact = (c) =>
  `<ellipse cx="${c.cx}" cy="${r2(c.base + P.contactDY)}" rx="${r2(c.rx + 5)}" ry="${r2(c.e + 4)}" fill="url(#contact)"/>`;

// What each output is, for the comment at the top of the file.
const ROLE = {
  macos: `Grid: macOS Big Sur. 824 px continuous-corner tile (corner 185.4, 60% smoothing) centred on
    1024 with 100 px margins. The tile's drop shadow is the only filter; the camera and disc
    shadows are plain gradients (a 9-slice for the camera, a radial for the disc).
    Layers (Icon Composer): #tile (background fill), #camera, #disc.`,
  linux: `Linux variant: app-icon.svg scaled by ${P.linuxScale} about the centre, so the tile is about
    ${Math.round(824 * P.linuxScale)} px (90% of the canvas) as GNOME and KDE expect, with a lighter drop shadow.
    Installed as hicolor/scalable/apps/openptp.svg.`,
  camera: `Icon Composer layer (camera) for OpenPTP.icon: the camera from app-icon.svg without the
    tile or shadows, scaled so the 824 px tile fills the canvas, which Icon Composer treats as
    the icon shape. Icon Composer adds the background, shadows and glass.`,
  disc: `Icon Composer layer (disc) for OpenPTP.icon: the disc from app-icon.svg without the
    tile or shadows, scaled so the 824 px tile fills the canvas, which Icon Composer treats as
    the icon shape. Icon Composer adds the background, shadows and glass.`,
};

// mode: "macos" (master), "linux" (bigger tile), "camera" or "disc" (Icon Composer layers).
function iconSvg(mode) {
  const withShadows = mode === "macos" || mode === "linux";
  const showTile = withShadows;
  const showCamera = mode !== "disc";
  const showDisc = mode !== "camera";
  const tileT = mode === "linux" ? P.linuxTileShadow : P.tileShadow;
  const scaleAbout = (k) => ` transform="translate(512 512) scale(${k}) translate(-512 -512)"`;
  const outerTransform =
    mode === "linux" ? scaleAbout(P.linuxScale)
    : mode === "camera" || mode === "disc" ? scaleAbout(r2((1024 / 824) * 10000) / 10000)
    : "";

  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <title>OpenPTP</title>
  <!--
    OpenPTP app icon: the back of a brand-neutral compact camera, its screen showing a
    photo, with an amber download disc knocked out of its lower-right corner. Photos on the
    camera, coming down to the computer. No lens, no brand, no text.
    ${ROLE[mode]}
    Palette: graphite tile ${P.tileTop} to ${P.tileBot}, light metal camera, the app accent
    #f2a33a on the disc only, and the accent's contrast colour ${P.arrow} for the arrow.
    Generated by packaging/icon/generate.mjs: change that, then run scripts/generate-icons.sh.
  -->
  <defs>
    <clipPath id="tile-clip"><path d="${TILE}"/></clipPath>
    <clipPath id="body-clip"><path d="${body}"/></clipPath>
    <clipPath id="photo-clip"><path d="${photoRect}"/></clipPath>
    <clipPath id="knockout"><path d="${knock}" clip-rule="evenodd"/></clipPath>
    <filter id="tile-shadow" x="-10%" y="-10%" width="120%" height="130%" color-interpolation-filters="sRGB">
      <feDropShadow dx="0" dy="${tileT.dy}" stdDeviation="${tileT.sd}" flood-color="#000" flood-opacity="${tileT.alpha}"/>
    </filter>

    ${vlin("tile-fill", 100, 924, [[0, P.tileTop], [1, P.tileBot]])}
    <radialGradient id="tile-lift" cx="512" cy="280" r="560" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#fff" stop-opacity="${P.tileLift}"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></radialGradient>
    ${vlin("tile-rim", 100, 924, [[0, "#fff", P.rim], [0.5, "#fff", 0.03], [1, "#fff", 0.07]])}

    ${withShadows ? camSh.defs : ""}
    ${withShadows ? radialShadow("disc-sh", D.x, D.y + ds.dy, D.r, ds.blur, ds.alpha) : ""}

    ${vlin("top-face", y0, y0 + P.T * 1.6, [[0, P.topA], [1, P.topB]])}
    ${vlin("back-face", y0 + P.T, y1, [[0, P.backA], [1, P.backB]])}
    ${vlin("back-edge", y0 + P.T, y0 + P.T + 36, [[0, "#fff", 0.75], [1, "#fff", 0]])}
    ${vlin("back-under", y1 - 80, y1, [[0, "#000", 0], [1, "#000", P.under]])}
    ${lin("sheen", x0, 0, x1, 0, [[0, "#000", 0.06 * P.sheen], [0.18, "#fff", 0.1 * P.sheen], [0.5, "#fff", 0], [0.85, "#000", 0.02 * P.sheen], [1, "#000", 0.08 * P.sheen]])}
    ${lin("dial-side", 0, 0, 1, 0, [[0, "#76767e"], [0.3, "#d9d9de"], [0.62, "#b0b0b8"], [1, "#68686f"]], false)}
    ${lin("shut-side", 0, 0, 1, 0, [[0, "#7a7a82"], [0.3, "#dadadf"], [0.62, "#b2b2ba"], [1, "#6c6c74"]], false)}
    ${lin("ctrl-cap", 0, 0, 0, 1, [[0, "#fbfbfc"], [1, "#e4e4e9"]], false)}
    <radialGradient id="contact"><stop offset="0.5" stop-color="#000" stop-opacity="${P.contact}"/><stop offset="1" stop-color="#000" stop-opacity="0"/></radialGradient>

    ${vlin("bezel", sy, sy + scrH, [[0, "#18181c"], [1, "#0e0e11"]])}
    ${vlin("sky", py, py + ph * 0.62, [[0, PH.sky[0]], [1, PH.sky[1]]])}
    ${lin("glass", sx, sy, sx + scrW * 0.75, sy + scrH, [[0, "#fff", P.glass], [0.6, "#fff", P.glass * 0.2], [1, "#fff", 0]])}

    ${vlin("pad-ring", pad.y - pad.r, pad.y + pad.r, [[0, "#94949c"], [1, "#74747c"]])}
    ${vlin("pad-btn", pad.y - pad.r * P.padIn, pad.y + pad.r * P.padIn, [[0, "#ececf0"], [1, "#c6c6cc"]])}
    ${vlin("disc-face", D.y - D.r, D.y + D.r, [[0, P.discA], [1, P.discB]])}
  </defs>
${showTile ? `
  <g id="tile"${outerTransform}>
    <path d="${TILE}" fill="url(#tile-fill)" filter="url(#tile-shadow)"/>
    <path d="${TILE}" fill="url(#tile-lift)"/>
    <path d="${TILE}" fill="none" stroke="url(#tile-rim)" stroke-width="4" clip-path="url(#tile-clip)"/>
  </g>` : ""}
${showCamera ? `
  <g id="camera" clip-path="url(#knockout)"${outerTransform}>
    ${withShadows ? `<!-- soft shadow on the tile -->
    ${camSh.shapes}` : ""}
    <!-- body: top face (silhouette) and back face (silhouette dropped by the top's depth) -->
    <path d="${body}" fill="url(#top-face)"/>
    <g clip-path="url(#body-clip)">
      <path d="${body}" transform="translate(0 ${P.T})" fill="url(#back-face)"/>
      <path d="${body}" transform="translate(0 ${P.T})" fill="none" stroke="url(#back-edge)" stroke-width="4"/>
      <rect x="${x0}" y="${r2(y1 - 80)}" width="${P.W}" height="80" fill="url(#back-under)"/>
      <rect x="${x0}" y="${y0}" width="${P.W}" height="${P.H}" fill="url(#sheen)"/>
    </g>
    <!-- top controls standing on the top face -->
    ${ctrlContact(shut)}
    ${ctrlContact(dial)}
    ${controls(shut, "shut")}
    ${controls(dial, "dial")}
    <!-- control wheel -->
    <circle cx="${pad.x}" cy="${pad.y}" r="${pad.r}" fill="url(#pad-ring)"/>
    <circle cx="${pad.x}" cy="${pad.y}" r="${r2(pad.r - 2)}" fill="none" stroke="#000" stroke-opacity="0.14" stroke-width="4"/>
    <circle cx="${pad.x}" cy="${pad.y}" r="${r2(pad.r * P.padIn)}" fill="url(#pad-btn)"/>
    <!-- screen showing a photo -->
    <path d="${screen}" fill="url(#bezel)"/>
    <g clip-path="url(#photo-clip)">
      ${scene}
    </g>
    <path d="${screen}" fill="url(#glass)"/>
  </g>` : ""}
${showDisc ? `
  <g id="disc"${outerTransform}>
    ${withShadows ? `<circle cx="${D.x}" cy="${r2(D.y + ds.dy)}" r="${D.r + ds.blur}" fill="url(#disc-sh)"/>` : ""}
    <circle cx="${D.x}" cy="${D.y}" r="${D.r}" fill="url(#disc-face)"/>
    <path d="${arrowPath}" fill="${P.arrow}"/>
  </g>` : ""}
</svg>
`;
  return svg.replace(/\n\s*\n/g, "\n");
}

const here = dirname(fileURLToPath(import.meta.url));
const outputs = [
  ["app-icon.svg", "macos"],
  ["app-icon-linux.svg", "linux"],
  ["OpenPTP.icon/Assets/camera.svg", "camera"],
  ["OpenPTP.icon/Assets/disc.svg", "disc"],
];
for (const [file, mode] of outputs) {
  writeFileSync(join(here, file), iconSvg(mode));
  console.log(`  packaging/icon/${file}`);
}
