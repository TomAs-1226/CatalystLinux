#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Turn the linked M0 binary into the image the Linux loader accepts.

    mkimage.py <raw.bin> <out.img> <__data_start> <__data_end> <__data_shadow>

The raw binary (objcopy -O binary of the ELF) starts at M0 address 0 and ends
with .data. This script
  * copies .data's initial bytes into .data_shadow, where Reset_Handler
    restores them from on every reset;
  * pads the image to exactly 32 KiB (the M0's TCM window) with 0xff;
  * fills image_size and crc32 in the image-info record at 0xC0
    (include/catalyst_m0_abi.h), CRC-32/IEEE over the whole image with the
    crc32 field taken as zero.
Only the standard library is used.
"""
import struct
import sys
import zlib

TCM_SIZE = 0x8000
INFO_OFF = 0xC0
MAGIC = 0x304D5443  # "CTM0"


def die(msg):
    sys.stderr.write("mkimage: " + msg + "\n")
    sys.exit(1)


def main(argv):
    if len(argv) != 6:
        die(__doc__.strip().splitlines()[2].strip())
    raw_path, out_path = argv[1], argv[2]
    data_start, data_end, shadow = (int(x, 0) for x in argv[3:6])

    raw = open(raw_path, "rb").read()
    if len(raw) > TCM_SIZE:
        die("binary is %d bytes, more than the 32 KiB TCM" % len(raw))
    if data_end < data_start or data_end > len(raw):
        die(".data [0x%x, 0x%x) is not inside the %d-byte binary" % (data_start, data_end, len(raw)))
    size = data_end - data_start
    if shadow < data_end or shadow + size > TCM_SIZE:
        die(".data_shadow at 0x%x does not fit" % shadow)

    img = bytearray(raw) + b"\xff" * (TCM_SIZE - len(raw))
    img[shadow:shadow + size] = raw[data_start:data_end]

    magic, abi, fw_version = struct.unpack_from("<III", img, INFO_OFF)
    if magic != MAGIC:
        die("no image-info record at 0x%x (magic 0x%08x)" % (INFO_OFF, magic))
    struct.pack_into("<II", img, INFO_OFF + 12, TCM_SIZE, 0)
    crc = zlib.crc32(bytes(img)) & 0xFFFFFFFF
    struct.pack_into("<I", img, INFO_OFF + 16, crc)

    with open(out_path, "wb") as f:
        f.write(img)
    print("mkimage: %s: %d bytes used of %d, .data %d bytes, abi %d, version 0x%06x, crc32 0x%08x"
          % (out_path, len(raw), TCM_SIZE, size, abi, fw_version, crc))


if __name__ == "__main__":
    main(sys.argv)
