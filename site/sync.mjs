// Copies ../docs into the site. The originals stay plain Markdown that reads well on GitHub.
import { cpSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';

const from = new URL('../docs/', import.meta.url);
const to = new URL('./src/content/docs/docs/', import.meta.url);
const raw = 'https://raw.githubusercontent.com/sirrryasir/whosgot/main/assets/';

rmSync(to, { recursive: true, force: true });
mkdirSync(to, { recursive: true });
for (const file of readdirSync(from).filter((f) => f.endsWith('.md'))) {
  const [, title, rest] = readFileSync(new URL(file, from), 'utf8').match(/^# (.+)\n+([^]*)$/) ?? [];
  if (!title) throw new Error(`docs/${file} must start with a "# Title" line`);
  const description = rest.split('\n\n')[0].replace(/\[([^\]]+)\]\([^)]+\)|[`*]/g, '$1');
  const body = rest
    .replace(/^These pages are also on the web.*\n+/m, '')
    .replace(/\]\((\w+)\.md(#[\w-]+)?\)/g, (_, page, hash = '') =>
      `](/docs/${page === 'README' ? '' : `${page}/`}${hash})`)
    .replace(/<picture>[^]*?srcset="([^"]+)"[^]*?alt="([^"]+)" src="([^"]+)"[^]*?<\/picture>/g,
      (_, dark, alt, light) =>
        `<img class="light:sl-hidden" alt="${alt}" src="${dark}" width="1884" height="1004" />\n` +
        `<img class="dark:sl-hidden" alt="${alt}" src="${light}" width="1884" height="1004" />`)
    .replaceAll(raw, '/');
  const head = {
    title,
    description,
    editUrl: `https://github.com/sirrryasir/whosgot/edit/main/docs/${file}`,
  };
  const yaml = Object.entries(head).map(([k, v]) => `${k}: ${JSON.stringify(v)}`).join('\n');
  writeFileSync(new URL(file === 'README.md' ? 'index.md' : file, to), `---\n${yaml}\n---\n\n${body}`);
}

for (const name of ['screen', 'stop'].flatMap((n) => [`${n}-dark.png`, `${n}-light.png`]).concat('social-preview.png')) {
  cpSync(new URL(`../assets/${name}`, import.meta.url), new URL(`./public/${name}`, import.meta.url));
}
