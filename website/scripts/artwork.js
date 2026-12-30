// Draws the pictures the app and the website share: just artwork
import {mkdir, writeFile} from "node:fs/promises";
import sharp from "sharp";

// Ember and Volt, the two brand colors, with the steps between them that keep their strength. See docs/design.md.
const RAMP = ["#ff6a3d", "#fe3f80", "#da3ac4", "#9f49f2", "#4a5dfd"];
const NIGHT = "#0e0b24";
// The card in emails, which can't be see-through there.
const CARD = "#181433";

const channels = (hex) => [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16));

/** The color `t` of the way from Ember (0) to Volt (1), darkened towards the night by `shade`. */
function tone(t, shade = 0) {
  const at = Math.min(Math.max(t, 0), 1) * (RAMP.length - 1);
  const step = Math.min(Math.floor(at), RAMP.length - 2);
  const [from, to, night] = [RAMP[step], RAMP[step + 1], NIGHT].map(channels);
  const mixed = from.map((value, i) => {
    const color = value + (to[i] - value) * (at - step);
    return Math.round(color + (night[i] - color) * shade);
  });
  return `rgb(${mixed.join(" ")})`;
}

/** A spread wing: feathers turning around one point, from Ember to Volt. */
function wing() {
  const count = 13;
  const defs = [];
  const feathers = [];
  for (let i = 0; i < count; i++) {
    const t = i / (count - 1);
    const length = 930 - 420 * t ** 1.35;
    const width = 128 - 34 * t;
    defs.push(`<linearGradient id="f${i}" x1="0" x2="1">
      <stop stop-color="${tone(t + .3, .72)}"/>
      <stop offset=".45" stop-color="${tone(t + .08, .12)}"/>
      <stop offset="1" stop-color="${tone(t - .06)}"/>
    </linearGradient>`);
    const outline = `M0 0C${length * .3} ${-width} ${length * .75} ${-width * 1.15} ${length * .95} ${-width * .75}`
      + `C${length * 1.035} ${-width * .5} ${length * 1.03} ${width * .2} ${length * .93} ${width * .26}`
      + `C${length * .7} ${width * .42} ${length * .3} ${width * .3} 0 0Z`;
    feathers.push(`<g transform="rotate(${-80 + 106 * t})">
      <path d="${outline}" fill="url(#f${i})" filter="url(#lift)"/>
      <path d="M${length * .12} ${-width * .16}Q${length * .6} ${-width * .5} ${length * .9} ${-width * .3}" fill="none" stroke="#fff" stroke-opacity=".22" stroke-width="3" stroke-linecap="round"/>
    </g>`);
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 1200" width="1200" height="1200">
    <defs>${defs.join("")}<filter id="lift" x="-20%" y="-60%" width="140%" height="220%"><feDropShadow dx="0" dy="-10" stdDeviation="16" flood-color="${NIGHT}" flood-opacity=".6"/></filter></defs>
    <g transform="translate(130 960)">${feathers.reverse().join("")}</g>
  </svg>`;
}

/** Soft light in the brand colors on a night sky. */
function glow(width, height) {
  const lights = [
    [.02, .0, .62, tone(1), .75],
    [.98, 1.0, .58, tone(0), .72],
    [.72, .98, .55, tone(.35), .6],
    [.45, .1, .5, tone(.75), .4],
    [1.0, .1, .4, tone(.6), .4],
  ];
  const defs = lights.map(([x, y, r, color, strength], i) => `<radialGradient id="l${i}" gradientUnits="userSpaceOnUse" cx="${x * width}" cy="${y * height}" r="${r * width}">
    <stop stop-color="${color}" stop-opacity="${strength}"/>
    <stop offset=".35" stop-color="${color}" stop-opacity="${strength * .5}"/>
    <stop offset=".7" stop-color="${color}" stop-opacity="${strength * .12}"/>
    <stop offset="1" stop-color="${color}" stop-opacity="0"/>
  </radialGradient>`);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><defs>${defs.join("")}</defs>
    <rect width="100%" height="100%" fill="${NIGHT}"/>${lights.map((_, i) => `<rect width="100%" height="100%" fill="url(#l${i})"/>`).join("")}</svg>`;
}

/** Two folders swapping files along two arcs. */
function exchange() {
  const folder = (x, y, turn, from, to, id) => `<g transform="translate(${x} ${y}) rotate(${turn})">
    <path d="M-150-92q0-28 28-28h72q16 0 26 13l16 21h130q28 0 28 28v150q0 28-28 28h-244q-28 0-28-28z" fill="${tone(from, .35)}"/>
    <rect x="-112" y="-112" width="212" height="150" rx="16" fill="#f4f4ff"/>
    <path d="M-78-78h120M-78-48h84" stroke="${tone(from)}" stroke-width="12" stroke-linecap="round"/>
    <rect x="-162" y="-36" width="324" height="166" rx="30" fill="url(#${id})"/></g>`;
  const fill = (id, from, to) => `<linearGradient id="${id}" x1="0" y1="0" x2="1" y2="1"><stop stop-color="${tone(from)}"/><stop offset="1" stop-color="${tone(to)}"/></linearGradient>`;
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 560" width="1350" height="840">
    <defs>${fill("warm", 0, .4)}${fill("cool", .7, 1)}${fill("there", .1, .9)}</defs>
    <g fill="none" stroke-linecap="round" stroke-width="18" stroke="url(#there)">
      <path d="M300 130C400 40 520 40 612 120" /><path d="M612 120l-6-52M612 120l-54-4"/>
      <path d="M600 440C500 525 390 525 296 446"/><path d="M296 446l8 52M296 446l54 0"/>
    </g>
    ${folder(210, 285, -8, 0, .4, "warm")}${folder(690, 285, 8, .9, 1, "cool")}
  </svg>`;
}

/** A screen showing hills in the brand colors. */
function computer() {
  const hill = (y, t, d) => `<path d="M60 ${y}${d}V430H60z" fill="${tone(t)}"/>`;
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 560" width="1350" height="840">
    <defs><linearGradient id="sky" x1="0" y1="0" x2="1" y2="1"><stop stop-color="${tone(1)}"/><stop offset="1" stop-color="${tone(.6)}"/></linearGradient>
      <linearGradient id="foot" x1="0" y1="0" x2="0" y2="1"><stop stop-color="${tone(.9, .55)}"/><stop offset="1" stop-color="${tone(.9, .25)}"/></linearGradient>
      <clipPath id="screen"><rect x="92" y="42" width="716" height="386" rx="26"/></clipPath></defs>
    <path d="M382 450h136l22 74H360z" fill="url(#foot)"/><rect x="290" y="512" width="320" height="28" rx="14" fill="${tone(.9, .25)}"/>
    <rect x="66" y="16" width="768" height="438" rx="46" fill="${tone(.9, .78)}" stroke="${tone(.9, .3)}" stroke-width="5"/>
    <g clip-path="url(#screen)"><rect width="900" height="560" fill="url(#sky)"/><circle cx="640" cy="150" r="58" fill="#ffd9a8"/>
      ${hill(290, .5, "C200 180 300 180 430 270S660 330 840 210")}${hill(330, .25, "C220 400 330 260 480 310S700 400 840 300")}${hill(400, 0, "C200 330 380 400 520 390S740 340 840 380")}</g>
  </svg>`;
}

/** Even noise, because a dark gradient on its own shows as stripes. */
async function grain(image) {
  const {data, info} = await image.removeAlpha().raw().toBuffer({resolveWithObject: true});
  let seed = 7;
  const random = () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let mixed = Math.imul(seed ^ (seed >>> 15), seed | 1);
    mixed ^= mixed + Math.imul(mixed ^ (mixed >>> 7), mixed | 61);
    return ((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32;
  };
  for (let i = 0; i < data.length; i += info.channels) {
    const noise = Math.round(random() * 5 - 2.5);
    for (let c = 0; c < 3; c++) data[i + c] = Math.min(255, Math.max(0, data[i + c] + noise));
  }
  return sharp(data, {raw: info});
}

/** The top of every email: the glow, a wing and the name. Its lower edge fades into the card below it. */
async function banner() {
  const [width, height] = [1200, 420];
  const name = await sharp({text: {
    text: '<span foreground="#f4f4ff">Zestrel</span>',
    font: "Unbounded ExtraBold 68",
    fontfile: `${APP}/fonts/Unbounded_800ExtraBold.ttf`,
    rgba: true,
  }}).png().toBuffer();
  const feathers = await picture(wing()).resize(640).extract({left: 0, top: 0, width: 500, height: 420}).png().toBuffer();
  const fade = Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><defs>
    <linearGradient id="f" x1="0" x2="0" y1="0" y2="1"><stop offset=".6" stop-color="${CARD}" stop-opacity="0"/><stop offset="1" stop-color="${CARD}"/></linearGradient></defs>
    <rect width="100%" height="100%" fill="url(#f)"/></svg>`);
  const lit = await picture(glow(width, 675)).extract({left: 0, top: 100, width, height}).png().toBuffer();
  return sharp(lit).composite([
    {input: feathers, left: 700, top: 0},
    {input: fade},
    {input: name, left: 80, top: 170},
  ]).jpeg({quality: 86, chromaSubsampling: "4:4:4"}).toBuffer();
}
const picture = (svg) => sharp(Buffer.from(svg));
const APP = "../apps/desktop/assets";
const SITE = "src/art";
const SERVER = "../apps/server/assets";
await Promise.all([APP, SITE].map((folder) => mkdir(folder, {recursive: true})));
const wings = await picture(wing()).webp({quality: 88, alphaQuality: 95}).toBuffer();
const sky = await (await grain(picture(glow(1920, 1080)))).webp({quality: 94}).toBuffer();
const screen = await picture(computer()).webp({quality: 90}).toBuffer();
const files = await picture(exchange()).webp({quality: 90}).toBuffer();
for (const [name, data] of [["wing", wings], ["glow", sky], ["exchange", files], ["computer", screen]]) await writeFile(`${SITE}/${name}.webp`, data);
await writeFile(`${APP}/glow.webp`, sky);
// The app's graphics library skips pixels when it shrinks a picture a lot, which makes edges jagged. So the app gets
// several sizes and picks the closest. The same widths are in apps/desktop/src/assets.rs.
const SIZES = {wing: [425, 600, 850, 1200], exchange: [84, 119, 169, 239, 338, 477, 675, 955]};
for (const [name, drawn] of [["wing", wing()], ["exchange", exchange()]]) {
  for (const width of SIZES[name]) {
    const small = await picture(drawn).resize(width).webp({quality: 92, alphaQuality: 100}).toBuffer();
    await writeFile(`${APP}/${name}-${width}.webp`, small);
  }
}
// For the corner of the screen where Windows shows running programs.
await writeFile(`${APP}/icon.png`, await sharp("public/icon.svg", {density: 288}).resize(64).png().toBuffer());
await mkdir(SERVER, {recursive: true});
await writeFile(`${SERVER}/mail.jpg`, await banner());
