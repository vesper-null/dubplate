#!/bin/sh
# Builds dubplate for Linux on Linux, inside Docker, as one static program that runs on any 64-bit
# Linux (musl, like the release download and the Docker image): linux/dubplate-linux-x86_64.
# Static means it names no system C library, so there's no oldest-Linux limit to check; the script
# checks that instead. It builds the last commit, not uncommitted edits.
#
#   sh tools/build-linux.sh             first run makes a small Docker image and builds everything
#                                       (about 5 minutes); later runs only rebuild what changed
#   sh tools/build-linux.sh --test      also runs tests/smoke_exe.py on it, and only puts it in place
#                                       if that passes
#   sh tools/build-linux.sh --install   --test, then installs it as ~/.local/bin/dubplate (this
#                                       computer's own copy; a dubplate already running keeps going
#                                       on the old one until it's restarted)
#
# Settings (environment):
#   CARGO_HOME   where downloaded crates are kept; default ~/.cargo, shared with your own cargo
#   OUT          where the program goes; default linux/dubplate-linux-x86_64
# Build files go to target/linux-musl/, so your own target/release build is left alone.
set -eu
cd "$(dirname "$0")/.."
. tools/checkout-head.sh

TEST=no
INSTALL=no
for a in "$@"; do
    case "$a" in
        --test) TEST=yes ;;
        --install) TEST=yes; INSTALL=yes ;;
        *) echo "usage: sh tools/build-linux.sh [--test] [--install]" >&2; exit 2 ;;
    esac
done

RUST=1.100            # the Rust release the build image is pinned to (as the Windows and Mac builds)
IMAGE="dubplate-linux-build:rust$RUST"
TARGET=x86_64-unknown-linux-musl
BUILD=target/linux-musl
BIN="$BUILD/$TARGET/release/dubplate"
OUT="${OUT:-linux/dubplate-linux-x86_64}"
CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"

if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
    echo "Making the build image $IMAGE (once)…"
    docker build -t "$IMAGE" - <<EOF
FROM rust:$RUST-alpine
# build-base + perl + linux-headers: OpenSSL's own build (SQLCipher needs it)
RUN apk add --no-cache musl-dev build-base perl linux-headers
EOF
fi

mkdir -p "$CARGO_HOME" "$(dirname "$OUT")"
checkout_head "$BUILD/checkout"
# run as you, so every file it writes is yours
docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp \
    -v "$PWD:/src" -w "/src/$BUILD/checkout" \
    -v "$CARGO_HOME:/cargo" -e CARGO_HOME=/cargo \
    -e CARGO_TARGET_DIR="/src/$BUILD" \
    "$IMAGE" cargo build --release --locked --target $TARGET

# static: no program loader named, so it runs on any Linux, old or new
if LC_ALL=C readelf -l "$BIN" | grep -q "program interpreter"; then
    echo "$BIN isn't static: it would only run on Linuxes like this one" >&2
    exit 1
fi
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$BUILD/checkout/Cargo.toml" | head -1)
if [ "$("$BIN" --version)" != "dubplate $VERSION" ]; then
    echo "$BIN says it's $("$BIN" --version), not dubplate $VERSION" >&2
    exit 1
fi
if [ $TEST = yes ]; then
    python3 "$BUILD/checkout/tests/smoke_exe.py" "$BIN"
fi
cp "$BIN" "$OUT.new" && mv "$OUT.new" "$OUT"
echo "Built $OUT ($(du -h "$OUT" | cut -f1)), version $VERSION"
if [ $INSTALL = yes ]; then
    mkdir -p "$HOME/.local/bin"
    install -m 755 "$OUT" "$HOME/.local/bin/dubplate"
    echo "Installed as $HOME/.local/bin/dubplate"
fi
