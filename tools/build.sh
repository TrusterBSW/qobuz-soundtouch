#!/bin/bash
# Build qobuz-soundtouch.
#
# usage: tools/build.sh [native|vm|speaker|all]
#   native   cargo build --release for this machine (glibc, dynamic)
#   vm       static x86_64 binary (musl): runs on any x86_64 Linux (Debian, Ubuntu, Alpine…)
#   speaker  static ARMv7 binary (musl) for the SoundTouch itself (~4 MB)
#
# Static builds use cargo-zigbuild (zig as the C cross-compiler for ring/rustls):
#   rustup target add x86_64-unknown-linux-musl armv7-unknown-linux-musleabihf
#   cargo install cargo-zigbuild
#   pip install ziglang          # or any `zig` in PATH
# Outputs: daemon/target/<target>/speaker/qobuz-soundtouch (profile "speaker": size-optimised, LTO)
set -euo pipefail
cd "$(dirname "$0")/../daemon"
what=${1:-all}
# Keep the builder's paths (home directory, user name) out of the binaries' panic messages.
cargo_home=${CARGO_HOME:-$HOME/.cargo}
rustup_home=${RUSTUP_HOME:-$HOME/.rustup}
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$rustup_home=/rustup --remap-path-prefix=$PWD=/build"
build_static() {
  local target=$1
  cargo zigbuild --profile speaker --target "$target"
  local out=target/$target/speaker/qobuz-soundtouch
  echo "built $out ($(stat -c %s "$out") bytes)"
}
case $what in
  native)  cargo build --release; echo "built target/release/qobuz-soundtouch" ;;
  vm)      build_static x86_64-unknown-linux-musl ;;
  speaker) build_static armv7-unknown-linux-musleabihf ;;
  all)     build_static x86_64-unknown-linux-musl; build_static armv7-unknown-linux-musleabihf ;;
  *) echo "usage: $0 [native|vm|speaker|all]"; exit 1 ;;
esac
