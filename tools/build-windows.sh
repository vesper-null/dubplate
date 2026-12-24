#!/bin/sh
# Builds dubplate.exe for 64-bit Windows on Linux, inside Docker, and puts it in windows/dubplate.exe,
# with its installer beside it: windows/dubplate-setup.exe (NSIS, tools/windows-installer.nsi).
# Uses the GNU toolchain for Windows (target x86_64-pc-windows-gnu, the mingw-w64 cross compiler):
# no Windows machine, Visual Studio or nmake needed, and SQLCipher's vendored OpenSSL builds as is.
# The exe needs only DLLs that come with Windows. It builds the last commit, not uncommitted edits.
#
#   sh tools/build-windows.sh           first run makes a small Docker image and builds everything
#                                       (about 4 minutes); later runs only rebuild what changed
#   sh tools/build-windows.sh --test    also runs tests/smoke_exe.py on the exe and tests/setup_wine.py
#                                       on the installer under Wine (a second image, made once), and
#                                       only puts them in place if both pass
#
# Settings (environment):
#   CARGO_HOME   where downloaded crates are kept; default ~/.cargo, shared with your own cargo
#   OUT          where the exe goes; default windows/dubplate.exe (the installer goes beside it)
# Build files go to target/windows-gnu/, so your own target/release build is left alone.
set -eu
cd "$(dirname "$0")/.."
. tools/checkout-head.sh

TEST=no
case "${1:-}" in
    --test) TEST=yes ;;
    "") ;;
    *) echo "usage: sh tools/build-windows.sh [--test]" >&2; exit 2 ;;
esac

RUST=1.100            # the Rust release the build image is pinned to
IMAGE="dubplate-windows-build:rust$RUST"
WINE_IMAGE="dubplate-windows-test:trixie"
NSIS_IMAGE="dubplate-windows-nsis:trixie"
TARGET=x86_64-pc-windows-gnu
BUILD=target/windows-gnu
EXE="$BUILD/$TARGET/release/dubplate.exe"
OUT="${OUT:-windows/dubplate.exe}"
SETUP="$BUILD/dubplate-setup.exe"
CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"

if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
    echo "Making the build image $IMAGE (once)…"
    docker build -t "$IMAGE" - <<EOF
FROM rust:$RUST-slim-trixie
# mingw-w64: C compiler and linker for Windows; perl + make: OpenSSL's own build (SQLCipher needs it)
RUN apt-get update && apt-get install -y --no-install-recommends gcc-mingw-w64-x86-64 perl make \\
    && rm -rf /var/lib/apt/lists/*
RUN rustup target add $TARGET
ENV CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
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

V=$(sed -n 's/^version = "\(.*\)"/\1/p' "$BUILD/checkout/Cargo.toml" | head -1)
if ! docker image inspect "$NSIS_IMAGE" >/dev/null 2>&1; then
    echo "Making the installer image $NSIS_IMAGE (once)…"
    docker build -t "$NSIS_IMAGE" - <<EOF
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends nsis && rm -rf /var/lib/apt/lists/*
EOF
fi
# (Windows' own version numbers are four plain numbers: 1.0.0-rc.3 is 1.0.0.0 there)
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/src" -w /src "$NSIS_IMAGE" \
    makensis -V2 -DVERSION="$V" -DNUMVERSION="${V%%-*}.0" -DEXE="/src/$EXE" \
    -DICON="/src/$BUILD/checkout/assets/icons/dubplate.ico" -DOUT="/src/$SETUP" \
    "/src/$BUILD/checkout/tools/windows-installer.nsi"

if [ $TEST = yes ]; then
    if ! docker image inspect "$WINE_IMAGE" >/dev/null 2>&1; then
        echo "Making the test image $WINE_IMAGE (once)…"
        docker build -t "$WINE_IMAGE" - <<EOF
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends wine wine64 python3 \\
    && rm -rf /var/lib/apt/lists/*
EOF
    fi
    echo "Smoke test under Wine…"
    # WINEDLLOVERRIDES: don't offer to install Wine's .NET / browser parts (nothing to click here)
    docker run --rm --user "$(id -u):$(id -g)" \
        -e WINEDEBUG=-all -e WINEDLLOVERRIDES="mscoree,mshtml=" \
        -e DUBPLATE_EXE="/src/$EXE" -v "$PWD:/src:ro" \
        "$WINE_IMAGE" sh -c "mkdir -p /tmp/home && export HOME=/tmp/home && wineboot -i >/dev/null 2>&1;
            python3 /src/$BUILD/checkout/tests/smoke_exe.py /src/tools/wine-dubplate.sh"
    echo "Installer test under Wine…"
    docker run --rm --user "$(id -u):$(id -g)" \
        -e WINEDEBUG=-all -e WINEDLLOVERRIDES="mscoree,mshtml=" -v "$PWD:/src:ro" \
        "$WINE_IMAGE" sh -c "mkdir -p /tmp/home && export HOME=/tmp/home && wineboot -i >/dev/null 2>&1;
            python3 /src/$BUILD/checkout/tests/setup_wine.py /src/$SETUP /src/$EXE $V"
fi

cp "$EXE" "$OUT"
cp "$SETUP" "$(dirname "$OUT")/dubplate-setup.exe"
# the guides in one page, beside the program (the release zips the two together)
python3 "$BUILD/checkout/tools/make-guide.py" "$BUILD/checkout/docs" "$(dirname "$OUT")/dubplate-guide.html" >/dev/null
echo "Built $OUT ($(du -h "$OUT" | cut -f1)) and its installer dubplate-setup.exe ($(du -h "$SETUP" | cut -f1)), version $V"
