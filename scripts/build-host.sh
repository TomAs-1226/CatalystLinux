#!/bin/bash
# Cross-compile catalyst-host for the CardputerZero (aarch64, musl): Catalyst
# Code's host, which the iPad reaches the handheld through (1.6.0, the
# Catalyst bridge). Run inside WSL after build-image.sh has built Buildroot's
# toolchain; build-shell.sh runs it at its end. The binary lands in
# ~/catalyst-linux-build/out/catalyst-host, where the image build picks it up.
#
# catalyst-host is not this repository's: it is built from a copy of Catalyst
# Code on this machine, read where CATALYST_HOST_SRC says (its host/ folder),
# /mnt/c/Users/User/CatalystCode/host by default. Nothing of it is copied
# here or published. Without it the image still builds, without the host
# (and the catalyst-host service with it); catalyst-bridge, which is the
# shell, is in the image either way.
#
# Linked as the shell is (build-shell.sh): against the image's own musl,
# dynamically, through Buildroot's cross gcc, for the CM0's Cortex-A53
# without its optional crypto instructions. ring, the host's TLS, has C and
# assembly of its own, built by the same compiler.
set -euo pipefail

BUILD="${CATALYST_BUILD:-$HOME/catalyst-linux-build}"
SRC="${CATALYST_HOST_SRC:-/mnt/c/Users/User/CatalystCode/host}"
TARGET=aarch64-unknown-linux-musl
CC="$BUILD/output/host/bin/aarch64-linux-gcc"
export PATH="$HOME/.cargo/bin:$PATH"

if [ ! -f "$SRC/Cargo.toml" ]; then
	echo "warning: no catalyst-host source at $SRC (set CATALYST_HOST_SRC): the image is built without catalyst-host" >&2
	exit 0
fi
if [ ! -x "$CC" ]; then
	echo "no cross compiler at $CC: run build-image.sh first (it builds Buildroot's toolchain)" >&2
	exit 1
fi

# Its own workspace and its own target folder, outside /mnt/c (the Windows
# filesystem is slow for many small files), apart from the shell's.
export CARGO_TARGET_DIR="$BUILD/host-target"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="$CC"
export CC_aarch64_unknown_linux_musl="$CC"
export AR_aarch64_unknown_linux_musl="${CC%gcc}ar"
export CFLAGS_aarch64_unknown_linux_musl="-mcpu=cortex-a53"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C target-cpu=cortex-a53 -C target-feature=-crt-static,-aes,-sha2"
# shellcheck disable=SC2086
if rustc --print cfg --target "$TARGET" $CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS | grep -qE 'target_feature="(aes|sha2|sha3|lse)"'; then
	echo "the build flags assume processor features the CardputerZero lacks" >&2
	exit 1
fi

# --locked: the copy's Cargo.lock is used as it is and never rewritten (the
# copy is someone else's working tree).
cargo build --release --locked --target "$TARGET" --manifest-path "$SRC/Cargo.toml"
mkdir -p "$BUILD/out"
cp "$CARGO_TARGET_DIR/$TARGET/release/catalyst-host" "$BUILD/out/"
ls -l "$BUILD/out/catalyst-host"
file "$BUILD/out/catalyst-host"
