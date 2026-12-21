# The website

The home page is `src/pages/index.astro`. The docs pages come from `../docs`: `sync.mjs` copies them in on every build, so edit the files there.

The terminal on the home page is whosgot itself, compiled to WebAssembly from `demo/`. It runs the same screen, engine and stop rules on a sample computer held in memory.

```sh
rustup target add wasm32-wasip1
npm ci
npm run demo            # builds public/whosgot.wasm
node demo/check.mjs     # drives it without a browser
npm run dev
BROWSER=/path/to/chromium node e2e.mjs   # tests the running site on phone and desktop sizes
```

`public/_redirects` gives the installers short addresses (`/sh`, `/install.sh`, `/install.ps1`). They forward to the newest GitHub release. `public/ps` is a small script that runs `/install.ps1` in a PowerShell process that allows scripts.

On Linux, do not build from an NTFS disk. Astro uses module names with a colon, and NTFS reads those in its own way.
