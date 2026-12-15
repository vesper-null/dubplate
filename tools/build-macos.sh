#!/bin/sh
# Builds dubplate for macOS on Linux, inside Docker, and puts it in mac/dubplate.app: one program for
# both Apple silicon and Intel Macs (a "universal" binary), like the one the old CI made, as a Mac app.
# Double-clicked, the app runs dubplate in a Terminal window (as Windows gives it a console window):
# its page opens in the browser, and closing the window stops it. Also mac/dubplate-macos.zip, the app
# zipped to copy to a Mac (a zip keeps the programs runnable; a plain copy over the network may not).
# Uses zig as the C compiler and linker (through cargo-zigbuild); zig carries macOS's C library, so
# no Mac and no Apple SDK are needed. The one Apple framework dubplate links, CoreFoundation, is
# described by a small stand-in in tools/mac-frameworks/; the Mac supplies the real one.
# Linux can't run Mac programs, so instead tools/macho-check.py checks what it can (macOS 11 and
# newer, only libraries that come with macOS, a valid signature for Apple silicon) and the program is
# only put in place if that passes. Try it on a Mac too, e.g.
# python3 tests/smoke_exe.py dubplate.app/Contents/MacOS/dubplate
#
#   sh tools/build-macos.sh       first run makes a Docker image and builds everything; later runs
#                                 only rebuild what changed
#
# Settings (environment):
#   CARGO_HOME   where downloaded crates are kept; default ~/.cargo, shared with your own cargo
#   OUT          where the app goes; default mac/dubplate.app (the zip goes next to it)
# Build files go to target/macos/, so your own target/release build is left alone.
# It builds the last commit, not uncommitted edits.
set -eu
cd "$(dirname "$0")/.."
. tools/checkout-head.sh

RUST=1.100            # the Rust release the image is pinned to
ZIG=0.17.1            # zig (from PyPI's ziglang package)
ZIGBUILD=0.24.1       # cargo-zigbuild
IMAGE="dubplate-macos-build:rust$RUST-zig$ZIG"
TARGET=universal2-apple-darwin
BUILD=target/macos
BIN="$BUILD/$TARGET/release/dubplate"
OUT="${OUT:-mac/dubplate.app}"
case "$OUT" in *.app) ;; *) echo "OUT must end in .app (it's replaced as a whole): $OUT" >&2; exit 1 ;; esac
CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"

if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
    echo "Making the build image $IMAGE (once)…"
    docker build -t "$IMAGE" - <<EOF
FROM rust:$RUST-slim-trixie
# perl + make: OpenSSL's own build (SQLCipher needs it); python3-pip: zig and cargo-zigbuild
RUN apt-get update && apt-get install -y --no-install-recommends perl make python3-pip \\
    && rm -rf /var/lib/apt/lists/*
RUN pip install --no-cache-dir --break-system-packages ziglang==$ZIG cargo-zigbuild==$ZIGBUILD
RUN rustup target add aarch64-apple-darwin x86_64-apple-darwin
EOF
fi

mkdir -p "$CARGO_HOME" "$(dirname "$OUT")"
checkout_head "$BUILD/checkout"
# run as you, so every file it writes is yours; -L framework= is where the CoreFoundation stand-in is.
# SQLCIPHER_OMIT_LOG_DEVICE: leaves out SQLCipher's optional logging to the Mac's system log (needs
# Apple's os/log.h; dubplate never turns that logging on)
docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp \
    -v "$PWD:/src" -w "/src/$BUILD/checkout" \
    -v "$CARGO_HOME:/cargo" -e CARGO_HOME=/cargo \
    -e CARGO_TARGET_DIR="/src/$BUILD" \
    -e ZIG_GLOBAL_CACHE_DIR="/src/$BUILD/zig-cache" \
    -e RUSTFLAGS="-L framework=/src/tools/mac-frameworks" \
    -e LIBSQLITE3_FLAGS="-DSQLCIPHER_OMIT_LOG_DEVICE" \
    -e MACOSX_DEPLOYMENT_TARGET=11.0 \
    "$IMAGE" sh -c "cargo zigbuild --release --locked --target $TARGET &&
                    python3 /src/tools/macho-check.py /src/$BIN"

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$BUILD/checkout/Cargo.toml" | head -1)

# the app and the zip (with the guide)
python3 "$BUILD/checkout/tools/make-guide.py" "$BUILD/checkout/docs" "$BUILD/dubplate-guide.html"
sh "$BUILD/checkout/tools/make-mac-app.sh" "$BIN" "$BUILD/checkout/assets/icons/dubplate.icns" "$VERSION" "$OUT" "$BUILD/dubplate-guide.html"
ZIP="$(dirname "$OUT")/dubplate-macos.zip"
echo "Built $OUT ($(du -sh "$OUT" | cut -f1)) and $ZIP ($(du -h "$ZIP" | cut -f1)), version $VERSION"
