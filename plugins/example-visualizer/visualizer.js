// momsory visualizer plugin API (example)
// The host runs this file inside a dedicated Web Worker (no DOM, no Tauri IPC).
// Define onFrame(data) and return an array of drawing commands executed on the
// main thread's canvas:
//   ["rect", x, y, w, h, fill, radius?]
//   ["vgradient", x, y, w, h, topColor, bottomColor, radius?]
//   ["circle", x, y, r, fill]
//   ["ring", x, y, r, stroke, lineWidth]
//   ["line", x1, y1, x2, y2, stroke, lineWidth]
//   ["polyline", [x, y, ...], stroke, lineWidth]
//   ["text", text, x, y, font, fill, align?]
// data = { bars: number[32] (0..1, low->high), width, height, dpr, playing, time }

function bandAverage(bars, from, to) {
  let sum = 0;
  let count = 0;
  for (let i = from; i < to && i < bars.length; i++) {
    sum += bars[i] || 0;
    count++;
  }
  return count > 0 ? sum / count : 0;
}

function onFrame(data) {
  const { bars, width, height, time } = data;
  const bass = bandAverage(bars, 0, 6);
  const mid = bandAverage(bars, 6, 16);
  const high = bandAverage(bars, 16, 32);
  const cx = width / 2;
  const cy = height / 2;
  const commands = [];

  commands.push(["ring", cx, cy, 10 + bass * 18, "rgba(255,164,43,0.9)", 2.5]);
  commands.push(["ring", cx, cy, 5 + mid * 12, "rgba(255,209,138,0.55)", 1.25]);
  commands.push(["circle", cx, cy, 2.5 + bass * 4, "#ffb43a"]);

  const orbitX = width * 0.32;
  const orbitY = height * 0.26;
  const colors = ["#ffa42b", "#ffd08a", "#7fb5ff"];
  const energies = [bass, mid, high];
  for (let i = 0; i < 3; i++) {
    const angle = time * (1.3 + i * 0.4) + (i * Math.PI * 2) / 3;
    const x = cx + Math.cos(angle) * orbitX;
    const y = cy + Math.sin(angle) * orbitY;
    commands.push(["circle", x, y, 2 + energies[i] * 4, colors[i]]);
  }
  return commands;
}
