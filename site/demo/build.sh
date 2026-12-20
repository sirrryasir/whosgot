#!/bin/sh
# Builds the browser demo: the real whosgot screen, engine and stop rules on a sample computer.
# Needs: rustup target add wasm32-wasip1, and wasm-opt (optional, makes the file smaller).
set -eu
cd "$(dirname "$0")"
if [ ! -d crossterm ]; then
  tmp=$(mktemp -d)
  curl -fsSL https://static.crates.io/crates/crossterm/crossterm-0.29.0.crate -o "$tmp/c.tgz"
  echo "d8b9f2e4c67f833b660cdb0a3523065869fb35570177239812ed4c905aeff87b  $tmp/c.tgz" | sha256sum -c -
  tar -xzf "$tmp/c.tgz" -C "$tmp"
  patch -s -d "$tmp/crossterm-0.29.0" -p1 < crossterm-wasm.patch
  mv "$tmp/crossterm-0.29.0" crossterm
fi
cargo build --release --locked --target wasm32-wasip1
out=${CARGO_TARGET_DIR:-target}/wasm32-wasip1/release/whosgot_demo.wasm
mkdir -p ../public
if command -v wasm-opt >/dev/null; then
  wasm-opt -Os --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals --enable-multivalue --enable-reference-types "$out" -o ../public/whosgot.wasm
else
  cp "$out" ../public/whosgot.wasm
fi
