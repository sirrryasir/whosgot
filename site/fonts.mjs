// Downloads the three fonts (all under the OFL licence), cut down to the characters this site uses.
// Run it again only when a character is missing: node fonts.mjs
import { writeFileSync, mkdirSync } from 'node:fs';

const latin = Array.from({ length: 95 }, (_, i) => String.fromCharCode(32 + i)).join('') + '’‘“”…·×•→←↑↓©';
const screen = '─│┌┐└┘├┤┬┴┼╭╮╰╯━┃═║▌▐█▀▄░▒▓●○◆◇■□▪▸▾▶▼▲△✓✗†‡↵⏎⇧⌫␣≥≤≠±⚠ℹ';
const fonts = [
  ['familjen', 'Familjen+Grotesk:wght@400..700', latin],
  ['schibsted', 'Schibsted+Grotesk:wght@400..900', latin],
  ['jetbrains', 'JetBrains+Mono:wght@400..700', latin + screen],
];
const browser = { 'user-agent': 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/140.0 Safari/537.36' };
mkdirSync('public/fonts', { recursive: true });
for (const [name, family, text] of fonts) {
  const css = await fetch(`https://fonts.googleapis.com/css2?family=${family}&text=${encodeURIComponent(text)}`, { headers: browser });
  const url = (await css.text()).match(/url\((https:[^)]+)\)/)?.[1];
  if (!url) throw new Error(`no font file for ${name}`);
  const file = Buffer.from(await (await fetch(url)).arrayBuffer());
  if (file.toString('latin1', 0, 4) !== 'wOF2') throw new Error(`${name} is not a woff2 file`);
  writeFileSync(`public/fonts/${name}.woff2`, file);
  console.log(name, file.length);
}
