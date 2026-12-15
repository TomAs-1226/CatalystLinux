# Catalyst Arc: U-Boot's boot script (compiled to boot.scr by post-image.sh).
# U-Boot's standard boot finds it on the boot partition (1, FAT) and runs it
# with devtype, devnum and distro_bootpart set.
#
# The card has two systems, A (partition 2) and B (partition 3), each with its
# kernel and device tree in a folder of the boot partition (slot-a/, slot-b/).
# slot.txt on the boot partition says which one starts ("slot=a" or
# "slot=b"); without it, A. If the chosen slot's kernel is missing, the
# other slot is tried, so a half-written slot never leaves the card unbootable.

setenv slot a
if load ${devtype} ${devnum}:${distro_bootpart} ${scriptaddr} slot.txt; then
	env import -t ${scriptaddr} ${filesize} slot
fi
if test "${slot}" != "b"; then
	setenv slot a
fi

for try in 1 2; do
	if test "${slot}" = "b"; then
		setenv rootpart 3
	else
		setenv rootpart 2
	fi
	if load ${devtype} ${devnum}:${distro_bootpart} ${kernel_addr_r} slot-${slot}/zImage; then
		if load ${devtype} ${devnum}:${distro_bootpart} ${fdt_addr_r} slot-${slot}/rk3506g-catalyst-arc.dtb; then
			setenv bootargs "console=ttyS0,1500000n8 earlycon=uart8250,mmio32,0xff0a0000 root=/dev/mmcblk0p${rootpart} rootfstype=ext4 ro rootwait panic=10 catalyst.slot=${slot}"
			echo "Catalyst Arc: starting system ${slot} (partition ${rootpart})"
			bootz ${kernel_addr_r} - ${fdt_addr_r}
		fi
	fi
	echo "Catalyst Arc: system ${slot} would not load, trying the other"
	if test "${slot}" = "b"; then
		setenv slot a
	else
		setenv slot b
	fi
done
echo "Catalyst Arc: neither system could be started"
