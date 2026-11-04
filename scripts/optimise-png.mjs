#!/usr/bin/env node
// Shrinks PNG files losslessly, with nothing beyond Node: drops an alpha channel that is
// fully opaque, picks the row filters that compress best and deflates at the highest level.
// Browser screenshots come out several times larger than they need to be.
//
// Usage: node scripts/optimise-png.mjs <file or folder>...
import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { deflateSync, inflateSync, constants } from "node:zlib";

const SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
/** Colour and size chunks worth keeping; text and timestamps are dropped. */
const KEEP = new Set(["sRGB", "gAMA", "cHRM", "iCCP", "pHYs"]);

const CRC_TABLE = new Int32Array(256).map((_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c;
});

function crc32(buf) {
  let c = -1;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
}

function chunk(type, data) {
  const out = Buffer.alloc(12 + data.length);
  out.writeUInt32BE(data.length, 0);
  out.write(type, 4, "latin1");
  data.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, 8 + data.length)), 8 + data.length);
  return out;
}

function decode(file) {
  const buf = readFileSync(file);
  if (!buf.subarray(0, 8).equals(SIGNATURE)) throw new Error(`${file} isn't a PNG`);
  let header = null;
  const idat = [];
  const kept = [];
  for (let pos = 8; pos < buf.length; ) {
    const length = buf.readUInt32BE(pos);
    const type = buf.toString("latin1", pos + 4, pos + 8);
    const data = buf.subarray(pos + 8, pos + 8 + length);
    pos += 12 + length;
    if (type === "IHDR") {
      header = {
        width: data.readUInt32BE(0),
        height: data.readUInt32BE(4),
        depth: data[8],
        colour: data[9],
        interlace: data[12],
      };
    } else if (type === "IDAT") idat.push(data);
    else if (type === "IEND") break;
    else if (KEEP.has(type)) kept.push({ type, data: Buffer.from(data) });
  }
  if (!header) throw new Error(`${file} has no IHDR`);
  const { width, height, depth, colour, interlace } = header;
  if (depth !== 8 || interlace !== 0 || (colour !== 2 && colour !== 6)) {
    throw new Error(`${file}: only 8-bit, non-interlaced RGB or RGBA PNGs are supported`);
  }
  const bpp = colour === 6 ? 4 : 3;
  const stride = width * bpp;
  const raw = inflateSync(Buffer.concat(idat));
  const pixels = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    const src = y * (stride + 1) + 1;
    const row = y * stride;
    const up = row - stride;
    for (let x = 0; x < stride; x++) {
      const a = x >= bpp ? pixels[row + x - bpp] : 0;
      const b = y > 0 ? pixels[up + x] : 0;
      const c = x >= bpp && y > 0 ? pixels[up + x - bpp] : 0;
      let predicted = 0;
      if (filter === 1) predicted = a;
      else if (filter === 2) predicted = b;
      else if (filter === 3) predicted = (a + b) >> 1;
      else if (filter === 4) predicted = paeth(a, b, c);
      pixels[row + x] = (raw[src + x] + predicted) & 0xff;
    }
  }
  return { width, height, bpp, pixels, kept, size: buf.length };
}

function paeth(a, b, c) {
  const p = a + b - c;
  const pa = Math.abs(p - a);
  const pb = Math.abs(p - b);
  const pc = Math.abs(p - c);
  return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
}

/** RGBA whose alpha is 255 everywhere becomes RGB. */
function dropOpaqueAlpha(image) {
  if (image.bpp !== 4) return image;
  const { pixels } = image;
  for (let i = 3; i < pixels.length; i += 4) if (pixels[i] !== 0xff) return image;
  const rgb = Buffer.alloc((pixels.length / 4) * 3);
  for (let i = 0, j = 0; i < pixels.length; i += 4, j += 3) {
    rgb[j] = pixels[i];
    rgb[j + 1] = pixels[i + 1];
    rgb[j + 2] = pixels[i + 2];
  }
  return { ...image, bpp: 3, pixels: rgb };
}

/** Filtered scanlines: one filter for every row, or per row the one with the smallest sum. */
function filterRows({ width, height, bpp, pixels }, mode) {
  const stride = width * bpp;
  const out = Buffer.alloc((stride + 1) * height);
  const candidate = Buffer.alloc(stride);
  for (let y = 0; y < height; y++) {
    const row = y * stride;
    const up = row - stride;
    let best = mode === "adaptive" ? -1 : mode;
    if (mode === "adaptive") {
      let bestScore = Infinity;
      for (let f = 0; f <= 4; f++) {
        let score = 0;
        for (let x = 0; x < stride; x++) {
          const v = (pixels[row + x] - predict(pixels, f, row, up, x, y, bpp)) & 0xff;
          score += v < 128 ? v : 256 - v;
        }
        if (score < bestScore) {
          bestScore = score;
          best = f;
        }
      }
    }
    for (let x = 0; x < stride; x++) candidate[x] = (pixels[row + x] - predict(pixels, best, row, up, x, y, bpp)) & 0xff;
    out[y * (stride + 1)] = best;
    candidate.copy(out, y * (stride + 1) + 1);
  }
  return out;
}

function predict(pixels, filter, row, up, x, y, bpp) {
  if (filter === 0) return 0;
  const a = x >= bpp ? pixels[row + x - bpp] : 0;
  if (filter === 1) return a;
  const b = y > 0 ? pixels[up + x] : 0;
  if (filter === 2) return b;
  if (filter === 3) return (a + b) >> 1;
  const c = x >= bpp && y > 0 ? pixels[up + x - bpp] : 0;
  return paeth(a, b, c);
}

function encode(image, kept) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(image.width, 0);
  header.writeUInt32BE(image.height, 4);
  header[8] = 8;
  header[9] = image.bpp === 4 ? 6 : 2;
  let best = null;
  for (const mode of [0, "adaptive"]) {
    for (const strategy of [constants.Z_DEFAULT_STRATEGY, constants.Z_FILTERED]) {
      const data = deflateSync(filterRows(image, mode), { level: 9, memLevel: 9, strategy });
      if (!best || data.length < best.length) best = data;
    }
  }
  return Buffer.concat([
    SIGNATURE,
    chunk("IHDR", header),
    ...kept.map((c) => chunk(c.type, c.data)),
    chunk("IDAT", best),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

function pngsIn(path) {
  if (statSync(path).isDirectory()) {
    return readdirSync(path)
      .filter((name) => name.toLowerCase().endsWith(".png"))
      .map((name) => join(path, name));
  }
  return [path];
}

const targets = process.argv.slice(2).flatMap(pngsIn);
if (targets.length === 0) {
  console.error("Usage: node scripts/optimise-png.mjs <file or folder>...");
  process.exit(1);
}
for (const file of targets) {
  const decoded = decode(file);
  const image = dropOpaqueAlpha(decoded);
  const out = encode(image, decoded.kept);
  const kb = (n) => `${Math.round(n / 1000)} KB`;
  if (out.length < decoded.size) {
    writeFileSync(file, out);
    console.log(`${file}: ${kb(decoded.size)} -> ${kb(out.length)}`);
  } else {
    console.log(`${file}: ${kb(decoded.size)}, already as small as this script gets it`);
  }
}
