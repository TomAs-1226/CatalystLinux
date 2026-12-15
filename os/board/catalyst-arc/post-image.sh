#!/bin/bash
# Catalyst Arc: assembles sdcard.img (see genimage.cfg for the layout) from
# u-boot-rockchip.bin, the kernel, the device tree, boot.scr and rootfs.ext4.
set -euo pipefail

BOARD_DIR="$(dirname "$0")"
STAGE="${BINARIES_DIR}/bootfs"
GENIMAGE_TMP="${BUILD_DIR}/genimage.tmp"
DTB=rk3506g-catalyst-arc.dtb

for f in u-boot-rockchip.bin zImage "$DTB" boot.scr rootfs.ext4; do
	if [ ! -s "${BINARIES_DIR}/$f" ]; then
		echo "post-image: ${BINARIES_DIR}/$f is missing" >&2
		exit 1
	fi
done

rm -rf "${STAGE}"
mkdir -p "${STAGE}/slot-a" "${STAGE}/slot-b"
cp "${BINARIES_DIR}/boot.scr" "${STAGE}/"
cp "${BINARIES_DIR}/zImage" "${BINARIES_DIR}/$DTB" "${STAGE}/slot-a/"
# Which system boot.scr starts: A (partition 2).
printf 'slot=a\n' >"${STAGE}/slot.txt"
echo "System B's kernel and device tree go here when a second system is written." >"${STAGE}/slot-b/README.txt"
cat >"${STAGE}/README.txt" <<'TXT'
Catalyst Linux for the Catalyst Arc: the card's boot drive.

authorized_keys  Put an SSH public key here (one per line, as in
                 ~/.ssh/authorized_keys) and the board lets that key log in
                 as root over SSH: it is added at each start.
slot.txt         Which system starts: slot=a or slot=b.
slot-a, slot-b   Each system's kernel (zImage) and device tree.
boot.scr         U-Boot's boot script (from boot.cmd in the source).

The board on Ethernet takes an address by DHCP, or 10.TE.AM.78 with none
(the team in /data/catalyst/robot). Over USB-C it is 192.168.7.1.
TXT

trap 'rm -rf "${ROOTPATH_TMP}"' EXIT
ROOTPATH_TMP="$(mktemp -d)"
rm -rf "${GENIMAGE_TMP}"

genimage \
	--rootpath "${ROOTPATH_TMP}" \
	--tmppath "${GENIMAGE_TMP}" \
	--inputpath "${BINARIES_DIR}" \
	--outputpath "${BINARIES_DIR}" \
	--config "${BOARD_DIR}/genimage.cfg"

# The one file to write to a card, named for what it is.
VERSION="$(sed -n 's/^version=//p' "${TARGET_DIR}/etc/catalyst/version")"
ln -f "${BINARIES_DIR}/sdcard.img" "${BINARIES_DIR}/catalyst-linux-${VERSION}.img"
echo "post-image: ${BINARIES_DIR}/catalyst-linux-${VERSION}.img"
