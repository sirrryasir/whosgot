// Drives the built demo without a browser: node demo/check.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { load } from '../src/scripts/whosgot.js';

const file = new URL('../public/whosgot.wasm', import.meta.url);
const app = await load(new WebAssembly.Module(readFileSync(file)));
let screen = [];
const show = (f) => {
  if (f.lines) screen = f.lines.map((l) => l.map(([t]) => t).join(''));
  return f;
};
const text = () => screen.join('\n');
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

show(app.start(120, 30));
if (process.argv.includes('--show')) console.log(text());
assert.equal(screen.length, 30);
assert.match(text(), /3210/);

for (const k of '/3210') show(app.key(k));
assert.equal(show(app.key('Enter')).port, '3210');
show(app.key('x'));
if (process.argv.includes('--show')) console.log(text());
show(app.tick());
// A `y` that comes right after `x` is ignored on purpose.
await wait(600);
show(app.tick());
show(app.key('y'));
let free = [];
for (let i = 0; i < 30 && !free.length; i++) {
  await wait(100);
  free = show(app.tick()).page.filter((p) => p[0] === 'free').flatMap((p) => p[1]);
}
assert.deepEqual(free, [3210]);
show(app.key('Escape'));
await wait(100);
show(app.tick());
if (process.argv.includes('--show')) console.log(text());

assert.ok(show(app.key('q')).page.some((p) => p[0] === 'quit'));
show(app.start(44, 20));
assert.match(text(), /3210/, 'a new start brings everything back');
if (process.argv.includes('--show')) console.log(text());
console.log('demo ok');
