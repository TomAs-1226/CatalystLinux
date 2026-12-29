#!/bin/sh
# Catalyst Arc: runs on the target tree before the root filesystem image is made.
set -eu

# Which version this is and when it was built. `built` is the same moment
# in the words BusyBox's date -s reads: the clock never starts earlier than
# this (catalyst-early).
VERSION="${CATALYST_VERSION:-$(cat "$BR2_EXTERNAL_CATALYST_PATH/VERSION")}-arc"
BUILT_AT="${CATALYST_BUILD_TIME:-$(date +%s)}"
mkdir -p "$TARGET_DIR/etc/catalyst"
printf 'version=%s\nbuild=%s\nbuilt=%s\nboard=catalyst-arc\n' "$VERSION" "$BUILT_AT" \
	"$(date -u -d "@$BUILT_AT" '+%Y-%m-%d %H:%M:%S')" >"$TARGET_DIR/etc/catalyst/version"

for f in etc/init.d/catalyst-early etc/init.d/catalyst-late etc/init.d/catalyst-console \
	etc/init.d/catalyst-net etc/init.d/catalyst-ssh etc/init.d/catalyst-usb etc/init.d/catalyst-zram \
	etc/init.d/catalyst-can etc/init.d/catalyst-ghostd etc/init.d/catalyst-arc-run \
	etc/init.d/catalyst-telemetryd etc/init.d/catalyst-perf \
	etc/init.d/catalyst-arc-jobs etc/init.d/catalyst-ledd \
	etc/init.d/catalyst-nt-web etc/init.d/catalyst-demo etc/init.d/catalyst-imu etc/init.d/catalyst-m0 \
	usr/sbin/catalyst-grow-data usr/sbin/catalyst-net usr/sbin/catalyst-ssh-toggle usr/sbin/catalyst-usb \
	usr/sbin/catalyst-can-set usr/bin/catalyst-status; do
	chmod 0755 "$TARGET_DIR/$f"
done
mkdir -p "$TARGET_DIR/data"

# --- what runs at boot, and in what order ---
#
#   sysinit   /sys and /dev
#   boot      catalyst-early (clock, /tmp, /data)
#   default   catalyst-late (name, log, hotplug, drivers), the serial login,
#             Ethernet, SSH, the USB-C gadget, compressed swap, the CPU's
#             clock and core plan (catalyst-perf, before what follows), the
#             link to the Cortex-M0 (catalyst-m0), the CAN bus,
#             the IMU check (catalyst-imu: rebinds the IMU once if it did not come up),
#             Catalyst Ghost (which stays off until /data/catalyst/ghostd.conf
#             turns it on), the robot program (/data/catalyst/autorun.arc,
#             when there is one, signed or explicitly allowed unsigned),
#             the read-only telemetry dashboard on port 5805, and the
#             background jobs the robot program calls (arc-jobs, once the
#             robot's address is known), the status LED and BOOT
#             button (catalyst-ledd), the board's own NT4 server and the
#             demo page on port 5806 (catalyst-nt-web), and the demo that
#             publishes to it (catalyst-demo)
#
# Buildroot's stock set (two dozen services meant for a general machine,
# several of which fail on a read-only root) is replaced outright.
R="$TARGET_DIR/etc/runlevels"
rm -rf "$R"
mkdir -p "$R/sysinit" "$R/boot" "$R/default" "$R/shutdown" "$R/nonetwork"
link() { ln -sf "/etc/init.d/$2" "$R/$1/$2"; }
link sysinit sysfs
link sysinit devfs
link boot catalyst-early
link default catalyst-late
link default catalyst-console
link default catalyst-net
link default catalyst-ssh
link default catalyst-usb
link default catalyst-zram
link default catalyst-perf
link default catalyst-m0
link default catalyst-can
link default catalyst-imu
link default catalyst-ghostd
link default catalyst-arc-run
link default catalyst-telemetryd
link default catalyst-arc-jobs
link default catalyst-ledd
link default catalyst-nt-web
link default catalyst-demo
link shutdown killprocs
link shutdown mount-ro

# Service scripts nothing above uses: OpenRC reads every one of them at each
# boot to work out the order, so the unused ones are pure delay (among them
# Dropbear's own, which would start SSH outside catalyst-ssh).
for script in "$TARGET_DIR"/etc/init.d/*; do
	name=$(basename "$script")
	case "$name" in
	functions.sh) continue ;;
	esac
	[ -n "$(find "$R" -name "$name" 2>/dev/null)" ] && continue
	rm -f "$script"
done

# The SSH keys for root live on the data partition, since / is read-only.
mkdir -p "$TARGET_DIR/root"
rm -rf "$TARGET_DIR/root/.ssh"
ln -s /data/ssh "$TARGET_DIR/root/.ssh"

cat >"$TARGET_DIR/etc/os-release" <<OS
NAME="Catalyst Linux"
ID=catalyst
VARIANT="Catalyst Arc"
VARIANT_ID=arc
VERSION_ID=$VERSION
PRETTY_NAME="Catalyst Linux $VERSION (Catalyst Arc)"
OS
