#!/bin/sh
# Builds everything into dist/: the installer and a zip-ready folder. Run from Git Bash.
set -e
cd "$(dirname "$0")/.."
target="${CARGO_TARGET_DIR:-$PWD/target/dist}"
target="$(cygpath -m "$target")"
sep="$(printf '\037')"
# The static runtime works on PCs without the Visual C++ redistributable; the rest keeps this
# PC's paths out of the programs.
export CARGO_ENCODED_RUSTFLAGS="-Ctarget-feature=+crt-static$sep--remap-path-prefix=$USERPROFILE\\.cargo=cargo$sep--remap-path-prefix=$(cygpath -w "$PWD")=neonshell$sep--remap-path-prefix=$target=target"
cargo build --release --locked --target-dir "$target" -p neonshell -p neonshell-window
NEONSHELL_FILES="$target/release" cargo build --release --locked --target-dir "$target" -p neonshell-setup
rm -rf dist
mkdir -p dist/Neonshell
cp "$target/release/neonshell.exe" "$target/release/neonshell-window.exe" "$target/release/ncmd.exe" LICENSE README.md dist/Neonshell/
cp window/assets/OFL.txt dist/Neonshell/JetBrainsMono-OFL.txt
cp "$target/release/neonshell-setup.exe" dist/
