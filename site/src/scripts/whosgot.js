// Loads whosgot.wasm, the real whosgot screen on a sample computer (see site/demo).
// The sample has no files, no network and no input, so most WASI calls just say "not here".
const BADF = 8;
const NOSYS = 52;

const KEYS = [
  'Enter', 'Escape', 'Backspace', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight',
  'Home', 'End', 'PageUp', 'PageDown', 'Delete', 'Tab',
];

export async function load(source) {
  let memory;
  const view = () => new DataView(memory.buffer);
  const wasi = {
    random_get(ptr, len) {
      crypto.getRandomValues(new Uint8Array(memory.buffer, ptr, len));
      return 0;
    },
    clock_time_get(id, _precision, ptr) {
      const ms = id === 0 ? Date.now() : performance.now();
      view().setBigUint64(ptr, BigInt(Math.round(ms * 1e6)), true);
      return 0;
    },
    environ_sizes_get(count, size) {
      view().setUint32(count, 0, true);
      view().setUint32(size, 0, true);
      return 0;
    },
    environ_get: () => 0,
    // A sleep. Nothing on the sample computer is slow, so there is nothing to wait for.
    poll_oneoff(_in, _out, n, done) {
      view().setUint32(done, n, true);
      return 0;
    },
    // Only a panic writes here.
    fd_write(_fd, iovs, n, written) {
      let text = '';
      let size = 0;
      for (let i = 0; i < n; i++) {
        const ptr = view().getUint32(iovs + i * 8, true);
        const len = view().getUint32(iovs + i * 8 + 4, true);
        text += new TextDecoder().decode(new Uint8Array(memory.buffer, ptr, len));
        size += len;
      }
      console.error(text);
      view().setUint32(written, size, true);
      return 0;
    },
    fd_prestat_get: () => BADF,
    proc_exit(code) {
      throw new Error(`whosgot demo ended with code ${code}`);
    },
  };
  const module = source instanceof WebAssembly.Module ? source : await WebAssembly.compileStreaming(source);
  for (const { name } of WebAssembly.Module.imports(module)) wasi[name] ??= () => NOSYS;
  const { exports } = await WebAssembly.instantiate(module, { wasi_snapshot_preview1: wasi });
  memory = exports.memory;
  exports._initialize?.();

  const frame = () => {
    const bytes = new Uint8Array(memory.buffer, exports.out_ptr(), exports.out_len());
    const out = JSON.parse(new TextDecoder().decode(bytes));
    if (out.error) throw new Error(out.error);
    return out;
  };
  return {
    start: (w, h) => (exports.start(w, h), frame()),
    resize: (w, h) => (exports.resize(w, h), frame()),
    tick: () => (exports.tick(), frame()),
    click: (x, y) => (exports.click(x, y), frame()),
    /** A key as `KeyboardEvent.key` names it, or null when whosgot has no such key. */
    key(name, shift = false) {
      const named = KEYS.indexOf(name);
      if (named < 0 && [...name].length !== 1) return null;
      exports.key(named < 0 ? name.codePointAt(0) : 0x110000 + named, shift ? 1 : 0);
      return frame();
    },
  };
}
