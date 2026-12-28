#!/bin/bash
# Compile the Catalyst Arc's device tree with every dtc warning a kernel
# `make W=1 dtbs` turns on (the kernel's normal build hides six of them), and
# fail if any warning is about a node the Arc's tree adds or changes.
# Warnings about nodes only Rockchip's rk3506.dtsi describes are listed, not
# counted: they are not this board's.
#
#   check-arc-dts.sh <kernel source dir> [dts]
#
# The dtc used is $DTC if set, else the kernel tree's own (scripts/dtc/dtc,
# which any kernel build leaves), else the system's.
set -euo pipefail

KSRC="${1:?usage: $0 <kernel source dir> [dts]}"
HERE="$(cd "$(dirname "$0")/.." && pwd)"
DTS="${2:-$HERE/os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts}"

DTC="${DTC:-$KSRC/scripts/dtc/dtc}"
[ -x "$DTC" ] || DTC="$(command -v dtc || true)"
if [ -z "$DTC" ]; then
	echo "check-arc-dts: no dtc (build the kernel's, or install device-tree-compiler)" >&2
	exit 2
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# As the kernel preprocesses a .dts (scripts/Makefile.lib, dtc_cpp_flags).
cpp -nostdinc -undef -D__DTS__ -x assembler-with-cpp \
	-I "$KSRC/arch/arm/boot/dts" -I "$KSRC/scripts/dtc/include-prefixes" -I "$KSRC/include" \
	"$DTS" -o "$TMP/arc.dts"

set +e
"$DTC" -I dts -O dtb -o "$TMP/arc.dtb" -b 0 \
	-Wunit_address_vs_reg -Wavoid_unnecessary_addr_size -Walias_paths \
	-Wgraph_child_address -Wsimple_bus_reg -Wunique_unit_address \
	"$TMP/arc.dts" 2>"$TMP/warnings.txt"
status=$?
set -e
if [ $status -ne 0 ]; then
	cat "$TMP/warnings.txt" >&2
	echo "check-arc-dts: the device tree does not compile" >&2
	exit 1
fi

# The nodes the Arc's tree adds or changes, as dtc names them in a warning.
ARC_NODES='(^|[ /(])(leds|led-status|memory@100000|regulator-5v0-sys|regulator-3v3|regulator-1v8|chosen|aliases|cpu0-opp-table|reserved-memory|serial@ff0a0000|mmc@ff480000|ethernet@ff4d0000|ethernet-phy@0|can@ff320000|spi@ff130000|imu@0|flow@1|i2c@ff040000|usb2-phy@ff2b0000|otg-port|host-port|usb@ff740000|usb@ff780000|adc@ff4e8000|tsadc@ff650000|gpio@ff940000|gpio@ff870000|gpio@ff1c0000|catalyst-arc|sensor-port-pins|flow-int-pin|sd-det-pin|imu-int-pin|status-led-pin|mcu@fff84000|rpmsg@7c00000|rpmsg-dma@7c20000|mcu@fff80000|mailbox@ff290000|mailbox@ff293000|crypto@ff700000|rng@ff710000)([:/ )]|$)'

total=$(grep -c 'Warning' "$TMP/warnings.txt" || true)
grep 'Warning' "$TMP/warnings.txt" | grep -E "$ARC_NODES" >"$TMP/arc.txt" || true
grep 'Warning' "$TMP/warnings.txt" | grep -v -E "$ARC_NODES" >"$TMP/soc.txt" || true
arc=$(wc -l <"$TMP/arc.txt")
soc=$(wc -l <"$TMP/soc.txt")

echo "check-arc-dts: $(basename "$DTS") compiles ($(stat -c %s "$TMP/arc.dtb") bytes); $total warnings with W=1 checks"
if [ "$soc" -gt 0 ]; then
	echo "  $soc about nodes only Rockchip's rk3506.dtsi/rk3502.dtsi describe (not the Arc's):"
	sed 's/^/    /' "$TMP/soc.txt"
fi
if [ "$arc" -gt 0 ]; then
	echo "  $arc about the Arc's own nodes:"
	sed 's/^/    /' "$TMP/arc.txt"
	exit 1
fi
echo "  none about the Arc's own nodes"
