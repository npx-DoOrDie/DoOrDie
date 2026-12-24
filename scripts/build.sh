#!/bin/sh
# Builds the smallest possible release binary: scripts/build.sh TARGET OUTPUT_FILE
#
# Rebuilding the standard library for size and without panic messages saves about 40 %. That needs
# unstable flags, so the pinned stable compiler is told to accept them. `cargo install` works
# without any of this and only yields a larger binary.
set -eu
target=$1
output=$2

export RUSTC_BOOTSTRAP=1
flags="-Zunstable-options -Cpanic=immediate-abort"
case $target in
    *-windows-msvc | *-linux-musl) flags="$flags -Ctarget-feature=+crt-static" ;;
esac
RUSTFLAGS="$flags" cargo build --release --locked --target "$target" \
    -Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size

suffix=
case $target in *-windows-*) suffix=.exe ;; esac
mkdir -p "$(dirname "$output")"
cp "${CARGO_TARGET_DIR:-target}/$target/release/doordie$suffix" "$output"
# rustc leaves the symbol table in Mach-O files.
case $target in *-apple-*) strip "$output" ;; esac
ls -l "$output"
