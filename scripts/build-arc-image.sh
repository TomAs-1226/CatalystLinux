#!/bin/bash
# Build the Catalyst Arc's microSD card image, from a clean checkout, on any
# Linux machine with Buildroot's usual host tools (gcc, make, wget, rsync,
# cpio, bc, file, unzip, perl, python3). Everything else is fetched at a
# pinned version and checked: Buildroot 2026.08.1, the Rockchip blobs, the
# kernel and U-Boot sources and the Rust toolchain (by Buildroot), and the
# crates arc-run needs (by cargo, at the versions userland/Cargo.lock pins).
#
#   scripts/build-arc-image.sh [buildroot targets...]
#
# A build takes about 25 minutes on the t5810 once its downloads are cached
# (a first build adds fetching them: the toolchain, kernel and U-Boot); the
# image lands in $CATALYST_ARC_BUILD/out/ (by default
# build-arc/out/ in the checkout) as catalyst-linux-<version>-arc.img.
# On Thomas's compute pool, from Windows:
#
#   pool push $HOME\dev\_worktrees\CatalystLinux-arc -H t5810
#   pool run -H t5810 --dir CatalystLinux-arc -- bash scripts/build-arc-image.sh
#   pool pull CatalystLinux-arc build-arc/out $HOME\dev\_worktrees\CatalystLinux-arc -H t5810
set -euo pipefail

HERE="$(cd "$(dirname "$0")/.." && pwd)"
BUILD="${CATALYST_ARC_BUILD:-$HERE/build-arc}"
BUILDROOT_VERSION=2026.08.1
BUILDROOT_SHA256=34fb7bea8a213ffde39cc02e61703391560f26e0850f03138c722d0b09880f2b
# rockchip-linux/rkbin at 2026-06-26: the RK3506's DDR init v1.08 and OP-TEE v2.50.
RKBIN_COMMIT=3e288fe814e059dd06833495f845cab04ac20a5c
RKBIN_FILES=(
	"bin/rk35/rk3506_ddr_750MHz_v1.08.bin 4aff156670ec4558efcac280541bd541df6684812369594c605b4bfb4854e8e9"
	"bin/rk35/rk3506_tee_v2.50.bin 25ecab701828b2c0381b026b3e3ab7b00a76114b92415208a1e8d3c8fbdb7065"
	"LICENSE 1b3cfbd212ef0e645b34aa6beee07343ce954a4f512338f12317ab297a9c9829"
)

OUTPUT="$BUILD/output"
mkdir -p "$BUILD/dl" "$OUTPUT" "$BUILD/out"
# Buildroot refuses a PATH with spaces or the current directory in it.
export PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
export BR2_DL_DIR="$BUILD/dl"

sha_ok() { echo "$2  $1" | sha256sum -c --status; }

# --- Buildroot ---
if [ ! -d "$BUILD/buildroot-$BUILDROOT_VERSION" ]; then
	echo "== Buildroot $BUILDROOT_VERSION"
	tarball="$BUILD/dl/buildroot-$BUILDROOT_VERSION.tar.xz"
	[ -s "$tarball" ] || wget -q -O "$tarball" "https://buildroot.org/downloads/buildroot-$BUILDROOT_VERSION.tar.xz"
	sha_ok "$tarball" "$BUILDROOT_SHA256" || { echo "Buildroot's tarball does not match its checksum" >&2; rm -f "$tarball"; exit 1; }
	tar -C "$BUILD" -xf "$tarball"
fi

# --- the Rockchip blobs, where board/catalyst-arc/rkbin.mk points the package ---
RKBIN="$OUTPUT/catalyst-rkbin"
for entry in "${RKBIN_FILES[@]}"; do
	read -r file sum <<<"$entry"
	if [ ! -s "$RKBIN/$file" ] || ! sha_ok "$RKBIN/$file" "$sum"; then
		echo "== rkbin $file"
		mkdir -p "$(dirname "$RKBIN/$file")"
		wget -q -O "$RKBIN/$file" "https://raw.githubusercontent.com/rockchip-linux/rkbin/$RKBIN_COMMIT/$file"
		sha_ok "$RKBIN/$file" "$sum" || { echo "rkbin $file does not match its checksum" >&2; rm -f "$RKBIN/$file"; exit 1; }
	fi
done
echo "rockchip-linux/rkbin $RKBIN_COMMIT" >"$RKBIN/SOURCE"

# --- the external tree, copied so a checkout on any filesystem works ---
rm -rf "$BUILD/os"
cp -r "$HERE/os" "$BUILD/os"
# ...and userland/, beside it: arc-run (package catalyst-arc-run) is built
# from its Rust workspace. Never its target/ (gigabytes of host builds).
rm -rf "$BUILD/userland"
rsync -a --exclude target --exclude .git "$HERE/userland/" "$BUILD/userland/"
# ...and firmware/: the M0 firmware and its loader (package catalyst-arc-m0).
rm -rf "$BUILD/firmware"
rsync -a --exclude build --exclude .deps --exclude target "$HERE/firmware/" "$BUILD/firmware/"
chmod +x "$BUILD/os/board/catalyst-arc/"*.sh

BR=(make -C "$BUILD/buildroot-$BUILDROOT_VERSION" O="$OUTPUT" BR2_EXTERNAL="$BUILD/os")
"${BR[@]}" catalyst_arc_defconfig

# Buildroot builds a local package once and never looks at its source again,
# so after the copy above a reused build directory would ship the previous
# build's binaries. Clean every package built from this checkout so each
# image is built from the source it claims (1.8.2's first build shipped
# 1.8.1's catalyst-demo this way).
for pkg in "$BUILD"/os/package/catalyst-*/; do
	name=$(basename "$pkg")
	grep -q '_SITE_METHOD = local' "$pkg$name.mk" 2>/dev/null || continue
	"${BR[@]}" "$name-dirclean"
done

# The device tree first, against the kernel's own sources: a mistake in it
# shows in a minute rather than after the whole build.
"${BR[@]}" host-dtc linux-patch
KSRC="$OUTPUT/build/linux-custom"
DTC="$OUTPUT/host/bin/dtc" bash "$HERE/scripts/check-arc-dts.sh" "$KSRC"

"${BR[@]}" "${@:-all}"

# Again with the kernel's own dtc, the one that made the .dtb on the card.
bash "$HERE/scripts/check-arc-dts.sh" "$KSRC" | tee "$BUILD/out/dts-check.txt"
# And whether every line of linux.fragment made it into the kernel's .config.
sh "$HERE/scripts/check-arc-kconfig.sh" "$KSRC/.config" | tee "$BUILD/out/kconfig-check.txt"

# The image of the version just built: an older one left in images/ by a
# previous build must never be the one copied out.
version="$(sed -n 's/^version=//p' "$OUTPUT/target/etc/catalyst/version")"
img="$OUTPUT/images/catalyst-linux-$version.img"
[ -s "$img" ] || { echo "no image for $version in $OUTPUT/images" >&2; exit 1; }
cp -f "$img" "$BUILD/out/"
name="$(basename "$img")"
(cd "$BUILD/out" && sha256sum "$name" >"$name.sha256")
echo
echo "== $BUILD/out/$name"
ls -lh "$BUILD/out/$name"
cat "$BUILD/out/$name.sha256"
