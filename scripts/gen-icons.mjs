// Generates the momsory app icons (PNG + ICO) without external dependencies.
// Usage: node scripts/gen-icons.mjs
import { deflateSync } from "node:zlib";
import { writeFileSync, mkdirSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const iconsDir = join(root, "src-tauri", "icons");
mkdirSync(iconsDir, { recursive: true });

// ---- PNG encoding -------------------------------------------------------
const crcTable = new Uint32Array(256);
for (let n = 0; n < 256; n++) {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  crcTable[n] = c >>> 0;
}
function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = crcTable[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const typeBuf = Buffer.from(type, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])));
  return Buffer.concat([len, typeBuf, data, crc]);
}

// ---- Icon artwork -------------------------------------------------------
function clamp01(v) {
  return Math.max(0, Math.min(1, v));
}
function smoothstep(edge0, edge1, x) {
  const t = clamp01((x - edge0) / (edge1 - edge0));
  return t * t * (3 - 2 * t);
}
// Signed distance to a rounded box centered at (0.5, 0.5).
function roundedBoxSdf(x, y, half, radius) {
  const dx = Math.abs(x - 0.5) - (half - radius);
  const dy = Math.abs(y - 0.5) - (half - radius);
  const ox = Math.max(dx, 0);
  const oy = Math.max(dy, 0);
  return Math.hypot(ox, oy) + Math.min(Math.max(dx, dy), 0) - radius;
}
function triangleSdf(px, py, ax, ay, bx, by, cx, cy) {
  // Signed distance is negative inside for a counter-clockwise triangle.
  const e0 = (bx - ax) * (py - ay) - (by - ay) * (px - ax);
  const e1 = (cx - bx) * (py - by) - (cy - by) * (px - bx);
  const e2 = (ax - cx) * (py - cy) - (ay - cy) * (px - cx);
  return Math.max(e0, e1, e2);
}
function sample(x, y) {
  // Returns [r, g, b, a] in 0..255 with straight alpha.
  const box = roundedBoxSdf(x, y, 0.46, 0.2);
  const boxAlpha = 1 - smoothstep(-0.004, 0.004, box);
  if (boxAlpha <= 0) return [0, 0, 0, 0];

  // Amber → orange diagonal gradient.
  const t = clamp01((x + y) / 2);
  let r = 255;
  let g = Math.round(186 - 92 * t);
  let b = Math.round(44 - 44 * t);

  // Subtle top highlight.
  const gloss = smoothstep(0.42, 0.0, y) * 0.14;
  r = Math.min(255, r + 255 * gloss);
  g = Math.min(255, g + 255 * gloss);
  b = Math.min(255, b + 255 * gloss);

  // Dark play triangle.
  const tri = triangleSdf(x, y, 0.39, 0.27, 0.39, 0.73, 0.72, 0.5);
  const triAlpha = 1 - smoothstep(-0.006, 0.006, tri);
  if (triAlpha > 0) {
    const dark = [22, 17, 12];
    r = Math.round(r * (1 - triAlpha) + dark[0] * triAlpha);
    g = Math.round(g * (1 - triAlpha) + dark[1] * triAlpha);
    b = Math.round(b * (1 - triAlpha) + dark[2] * triAlpha);
  }
  return [r, g, b, Math.round(255 * boxAlpha)];
}

function render(size) {
  const samples = 4; // 4x4 supersampling for smooth edges
  const rgba = Buffer.alloc(size * size * 4);
  for (let py = 0; py < size; py++) {
    for (let px = 0; px < size; px++) {
      let r = 0, g = 0, b = 0, a = 0;
      for (let sy = 0; sy < samples; sy++) {
        for (let sx = 0; sx < samples; sx++) {
          const x = (px + (sx + 0.5) / samples) / size;
          const y = (py + (sy + 0.5) / samples) / size;
          const [sr, sg, sb, sa] = sample(x, y);
          r += sr * sa;
          g += sg * sa;
          b += sb * sa;
          a += sa;
        }
      }
      const i = (py * size + px) * 4;
      if (a > 0) {
        rgba[i] = Math.round(r / a);
        rgba[i + 1] = Math.round(g / a);
        rgba[i + 2] = Math.round(b / a);
        rgba[i + 3] = Math.round(a / (samples * samples));
      }
    }
  }
  return rgba;
}

function encodePng(size) {
  const rgba = render(size);
  const raw = Buffer.alloc((size * 4 + 1) * size);
  for (let y = 0; y < size; y++) {
    raw[y * (size * 4 + 1)] = 0; // filter: none
    rgba.copy(raw, y * (size * 4 + 1) + 1, y * size * 4, (y + 1) * size * 4);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // color type RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", deflateSync(raw, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

function encodeIco(pngs) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(pngs.length, 4);
  const entries = [];
  let offset = 6 + 16 * pngs.length;
  for (const { size, data } of pngs) {
    const entry = Buffer.alloc(16);
    entry[0] = size >= 256 ? 0 : size;
    entry[1] = size >= 256 ? 0 : size;
    entry[2] = 0;
    entry[3] = 0;
    entry.writeUInt16LE(1, 4);
    entry.writeUInt16LE(32, 6);
    entry.writeUInt32LE(data.length, 8);
    entry.writeUInt32LE(offset, 12);
    entries.push(entry);
    offset += data.length;
  }
  return Buffer.concat([header, ...entries, ...pngs.map((p) => p.data)]);
}

const sizes = [16, 32, 48, 128, 256];
const pngs = new Map();
for (const size of sizes) pngs.set(size, encodePng(size));

writeFileSync(join(iconsDir, "32x32.png"), pngs.get(32));
writeFileSync(join(iconsDir, "128x128.png"), pngs.get(128));
writeFileSync(join(iconsDir, "128x128@2x.png"), pngs.get(256));
writeFileSync(join(iconsDir, "icon.png"), pngs.get(256));
writeFileSync(
  join(iconsDir, "icon.ico"),
  encodeIco([32, 48, 128, 256].map((size) => ({ size, data: pngs.get(size) })))
);
console.log("Generated icons in", iconsDir);
