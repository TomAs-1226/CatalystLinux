#!/bin/sh
# The Catalyst Arc's own tests that need no board and no Buildroot: any Linux
# machine with a C compiler and a POSIX sh (the t5810 runs them in seconds).
#
#   sh scripts/test-arc.sh
#
#  1. Every shell script the Arc's root filesystem carries parses (sh -n),
#     and passes shellcheck when it is installed.
#  2. catalyst-status, against a made-up /proc, /sys and `ip` output.
#  3. catalyst-can-set refuses rates that are not numbers or out of range.
#  4. catalyst-ghostd: off by default, and `ghostd run`'s arguments from its config.
#  5. catalyst-arc-run: nothing to run is a clean boot, autorun.off switches it
#     off, a program `arc-run check --board` refuses is not started, and an
#     admitted one starts as `arc-run run /data/catalyst/autorun.arc`.
#  6. catalyst-telemetryd: on by default, its environment from its config, and
#     values that would reach OpenRC's eval refused.
#  7. catalyst-can: what it runs for auto (the default), off, fixed rates and
#     a config it cannot read.
#  8. catalyst-perf: the boot cap without a qualification, the qualified
#     maximum with boost, another chip's or an unfinished qualification
#     ignored, MAX held to the qualification, the governor, interrupts on
#     core 0, and a board without cpufreq.
#  9. The core plan (cpus.sh): ghostd on core 1 at SCHED_FIFO, telemetryd off
#     it, bad values ignored, and nothing pinned without taskset.
# 10. catalyst-arc-jobs: off without a robot address, the address from the team,
#     its arguments from its config and the core plan, unsafe values refused.
# 11. catalyst-nt-web and catalyst-demo: installed, executable and started at
#     boot (post-build), on by default, their settings from their configs,
#     unsafe values refused, the demo after the NT server, both off core 1.
# 12. catalyst-imu: started at boot before the IMU's readers; leaves a bound
#     IMU alone; otherwise opens exactly SPI1's two clock gates and rebinds
#     spi1.0 once; does nothing on a board without spi1.0.
# 13. catalyst-m0: built, installed where its service runs it, started at boot
#     after the M0's loader (catalyst-late), the only owner of the endpoint.
# (arc-run, the .arc runtime, is userland/crates/arc-runtime: `cargo test`;
# the CAN prober's decisions are userland/crates/arc-can's `cargo test`;
# catalyst-cpu's are userland/crates/arc-cpu's.)
set -eu

HERE="$(cd "$(dirname "$0")/.." && pwd)"
OV="$HERE/os/board/catalyst-arc/rootfs-overlay"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
fail=0
ok() { echo "ok   $*"; }
bad() { echo "FAIL $*"; fail=$((fail + 1)); }

# --- 1. the scripts parse ---
for f in "$OV"/etc/init.d/* "$OV"/usr/sbin/* "$OV"/usr/bin/* \
	"$HERE"/os/board/catalyst-arc/post-build.sh; do
	head -n 1 "$f" | grep -q '^#!.*sh' || continue
	if sh -n "$f" 2>"$T/err"; then :; else bad "sh -n $f"; cat "$T/err"; fi
done
sh -n "$OV/usr/lib/catalyst/cpus.sh" || bad "sh -n cpus.sh"
ok "every script parses"
if command -v shellcheck >/dev/null 2>&1; then
	# openrc-run scripts are sh with a few names defined by OpenRC.
	if shellcheck -s sh -S error "$OV"/etc/init.d/catalyst-can "$OV"/usr/sbin/catalyst-can-set \
		"$OV"/usr/bin/catalyst-status "$OV"/etc/init.d/catalyst-ghostd "$OV"/etc/init.d/catalyst-arc-run \
		"$OV"/etc/init.d/catalyst-telemetryd "$OV"/etc/init.d/catalyst-perf "$OV"/usr/lib/catalyst/cpus.sh \
		"$OV"/etc/init.d/catalyst-arc-jobs "$OV"/etc/init.d/catalyst-nt-web "$OV"/etc/init.d/catalyst-demo \
		"$OV"/etc/init.d/catalyst-m0; then
		ok "shellcheck (errors) on the Arc scripts"
	else
		bad "shellcheck"
	fi
fi

# --- 2. catalyst-status on a made-up board ---
R="$T/root"
mkdir -p "$R/etc/catalyst" "$R/proc" "$R/sys/class/thermal/thermal_zone0" \
	"$R/sys/class/net/eth0" "$R/sys/class/net/can0" "$R/sys/bus/platform/devices/fff84000.mcu" "$R/ip" \
	"$R/sys/bus/iio/devices/iio:device0" "$R/sys/bus/iio/devices/iio:device1" \
	"$R/sys/bus/iio/devices/iio:device2" "$R/dev" "$R/run/catalyst" \
	"$R/sys/devices/system/cpu/cpu0/cpufreq" "$R/sys/class/thermal/cooling_device0" "$R/data/catalyst"
printf 'version=1.8.5-arc\nbuild=1\n' >"$R/etc/catalyst/version"
echo "1234.56 2000.00" >"$R/proc/uptime"
echo "0.15 0.10 0.05 1/80 321" >"$R/proc/loadavg"
echo 48250 >"$R/sys/class/thermal/thermal_zone0/temp"
printf 'MemTotal:         124000 kB\nMemFree:  10000 kB\nMemAvailable:      81920 kB\n' >"$R/proc/meminfo"
echo "120 MB free of 3500 MB" >"$R/data-df"
echo up >"$R/sys/class/net/eth0/operstate"
echo "2: eth0    inet 10.58.5.78/8 brd 10.255.255.255 scope global eth0" >"$R/ip/-4_-o_addr_show_eth0"
echo up >"$R/sys/class/net/can0/operstate"
printf '%s\n' \
	'3: can0: <NOARP,UP,LOWER_UP,ECHO> mtu 16 qdisc pfifo_fast state UP mode DEFAULT group default qlen 256' \
	'    link/can  promiscuity 0 minmtu 0 maxmtu 0 ' \
	'    can state ERROR-ACTIVE (berr-counter tx 0 rx 0) restart-ms 100 ' \
	'	  bitrate 1000000 sample-point 0.750 ' \
	'	  tq 25 prop-seg 14 phase-seg1 15 phase-seg2 10 sjw 1' \
	'	  re-started bus-errors arbit-lost error-warn error-pass bus-off' \
	'	  2          5          0          1          0          2         ' \
	>"$R/ip/-details_-statistics_link_show_can0"
echo lsm6ds3tr-c_accel >"$R/sys/bus/iio/devices/iio:device0/name"
echo lsm6ds3tr-c_gyro >"$R/sys/bus/iio/devices/iio:device1/name"
echo ff4e8000.adc >"$R/sys/bus/iio/devices/iio:device2/name"
echo linked >"$R/sys/bus/platform/devices/fff84000.mcu/state"
touch "$R/dev/rpmsg_ctrl0"
echo 1416000 >"$R/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq"
echo 1416000 >"$R/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"
echo performance >"$R/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor"
echo cpufreq-cpu0 >"$R/sys/class/thermal/cooling_device0/type"
echo 0 >"$R/sys/class/thermal/cooling_device0/cur_state"
printf 'SERIAL=ab12\nQUALIFIED_KHZ=1416000\nMAX=auto\n' >"$R/data/catalyst/cpu.conf"
printf 'phase=fixed\nmode=classic\nbitrate=1000000\nlisten_only=no\nsince=5\n' >"$R/run/catalyst/can"

cat >"$T/want" <<'EOF'
version: 1.8.5-arc
uptime: 1234s
load: 0.15 0.10 0.05
temp: 48.2 C
cpu: 1416 MHz performance, max 1416 MHz, qualified 1416 MHz, not throttled
memory: 80 MB free of 121 MB
data: 120 MB free of 3500 MB
eth0: up 10.58.5.78/8
usb0: none
can: ERROR-ACTIVE 1000000, 2 restarts, 5 bus errors
can-mode: 1000000 classic (fixed)
imu: lsm6ds3tr-c_accel lsm6ds3tr-c_gyro
m0: linked, 1 rpmsg devices
ssh: on
EOF
CATALYST_STATUS_ROOT="$R" sh "$OV/usr/bin/catalyst-status" >"$T/got" 2>"$T/err" || true
if cmp -s "$T/want" "$T/got"; then ok "catalyst-status"; else bad "catalyst-status"; diff "$T/want" "$T/got" || true; cat "$T/err"; fi
if [ "$(CATALYST_STATUS_ROOT="$R" sh "$OV/usr/bin/catalyst-status" temp)" = "48.2 C" ]; then
	ok "catalyst-status temp"
else
	bad "catalyst-status temp"
fi
if CATALYST_STATUS_ROOT="$R" sh "$OV/usr/bin/catalyst-status" nonsense >/dev/null 2>&1; then
	bad "catalyst-status nonsense should fail"
else
	ok "catalyst-status refuses an unknown name"
fi
# The CPU held down by the thermal zone, and a board never qualified.
echo 3 >"$R/sys/class/thermal/cooling_device0/cur_state"
echo 1008000 >"$R/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq"
mv "$R/data/catalyst/cpu.conf" "$T/cpu.conf.saved"
got=$(CATALYST_STATUS_ROOT="$R" sh "$OV/usr/bin/catalyst-status" cpu)
want="1008 MHz performance, max 1416 MHz, not qualified, throttled (cooling state 3)"
if [ "$got" = "$want" ]; then ok "catalyst-status cpu throttled"; else bad "catalyst-status cpu throttled: $got"; fi
mv "$T/cpu.conf.saved" "$R/data/catalyst/cpu.conf"
echo 0 >"$R/sys/class/thermal/cooling_device0/cur_state"
# auto, still listening: an FD link in listen-only, and what the prober says.
printf '%s\n' \
	'3: can0: <NOARP,UP,LOWER_UP,ECHO> mtu 72 qdisc pfifo_fast state UP mode DEFAULT group default qlen 256' \
	'    link/can  promiscuity 0 minmtu 0 maxmtu 0 ' \
	'    can <LISTEN-ONLY,FD> state ERROR-ACTIVE (berr-counter tx 0 rx 0) restart-ms 100 ' \
	'	  bitrate 1000000 sample-point 0.800 ' \
	'	  dbitrate 8000000 dsample-point 0.736 ' \
	'	  re-started bus-errors arbit-lost error-warn error-pass bus-off' \
	'	  0          0          0          0          0          0         ' \
	>"$R/ip/-details_-statistics_link_show_can0"
printf 'phase=probing\nmode=fd\nbitrate=1000000\ndbitrate=8000000\nlisten_only=yes\nsince=5\n' >"$R/run/catalyst/can"
got="$(CATALYST_STATUS_ROOT="$R" sh "$OV/usr/bin/catalyst-status" can)|$(CATALYST_STATUS_ROOT="$R" sh "$OV/usr/bin/catalyst-status" can-mode)"
want="ERROR-ACTIVE 1000000/8000000 FD listen-only, 0 restarts, 0 bus errors|probing (listen-only, trying 1000000/8000000 FD)"
if [ "$got" = "$want" ]; then ok "catalyst-status can while probing"; else bad "catalyst-status can while probing: $got"; fi
for st in "phase=found mode=fd bitrate=1000000 dbitrate=5000000|1000000/5000000 FD (auto, found)" \
	"phase=holding mode=fd bitrate=1000000 dbitrate=8000000|holding (listen-only, 1000000/8000000 FD, data rate not yet seen)" \
	"phase=off mode=off|off"; do
	echo "${st%%|*}" | tr ' ' '\n' >"$R/run/catalyst/can"
	got=$(CATALYST_STATUS_ROOT="$R" sh "$OV/usr/bin/catalyst-status" can-mode)
	if [ "$got" = "${st#*|}" ]; then ok "catalyst-status can-mode: $got"; else bad "catalyst-status can-mode: '$got', want '${st#*|}'"; fi
done

# A bare board: nothing there, and nothing breaks.
mkdir -p "$T/empty"
if CATALYST_STATUS_ROOT="$T/empty" sh "$OV/usr/bin/catalyst-status" >"$T/got" 2>"$T/err" &&
	grep -qx 'can: none' "$T/got" && grep -qx 'can-mode: none' "$T/got" && grep -qx 'imu: none' "$T/got" &&
	grep -qx 'cpu: none' "$T/got" &&
	[ ! -s "$T/err" ]; then
	ok "catalyst-status on a bare board"
else
	bad "catalyst-status on a bare board"; cat "$T/got" "$T/err"
fi

# --- 3. catalyst-can-set refuses nonsense before touching anything ---
for args in "fast" "1000000 5M" "1 2 3" "2000000" "5000" "1000000 500000" "1000000 9000000"; do
	# shellcheck disable=SC2086
	if sh "$OV/usr/sbin/catalyst-can-set" $args >/dev/null 2>&1; then
		bad "catalyst-can-set $args should fail"
	else
		ok "catalyst-can-set refuses '$args'"
	fi
done

# --- 4. catalyst-ghostd builds `ghostd run` from its config, and is off without one ---
ghost() {
	# OpenRC's helpers, stood in for: default_start prints what would run.
	CATALYST_GHOSTD_CONF="$1" sh -c '
		einfo() { echo "info: $*"; }; eerror() { echo "error: $*"; }
		default_start() { echo "run: $command $command_args"; }
		. "$0"; start' "$OV/etc/init.d/catalyst-ghostd"
}
if ghost "$T/none.conf" | grep -q '^info: Catalyst Ghost is off'; then ok "ghostd off with no config"; else bad "ghostd off with no config"; fi
if ghost "$OV/etc/catalyst/ghostd.conf.example" | grep -q '^info: Catalyst Ghost is off'; then
	ok "ghostd off with the example as shipped"
else
	bad "ghostd off with the example as shipped"
fi
sed 's/^ENABLED=no/ENABLED=yes/' "$OV/etc/catalyst/ghostd.conf.example" >"$T/on.conf"
want="run: /usr/bin/ghostd run --rio 10.58.5.2 --base Ghost/Rebuilt --flow /dev/spidev1.1 --flow-cpm 4000 --flow-rotate 0 --flow-mirror no --flow-offset 0.0,0.0 --flow-sign +1 --imu x,y,z --imu-hz 208"
if [ "$(ghost "$T/on.conf")" = "$want" ]; then ok "ghostd run's arguments (pose only)"; else bad "ghostd run's arguments (pose only)"; ghost "$T/on.conf"; fi
sed 's/^NAME=$/NAME=auto-left/' "$T/on.conf" >"$T/follow.conf"
want="run: /usr/bin/ghostd run --rio 10.58.5.2 --deploy /data/ghost/deploy --name auto-left --base Ghost/Rebuilt --flow /dev/spidev1.1 --flow-cpm 4000 --flow-rotate 0 --flow-mirror no --flow-offset 0.0,0.0 --flow-sign +1 --imu x,y,z --imu-hz 208"
if [ "$(ghost "$T/follow.conf")" = "$want" ]; then ok "ghostd run's arguments (following a ghost)"; else bad "ghostd run's arguments (following a ghost)"; ghost "$T/follow.conf"; fi
printf 'ENABLED=yes\n' >"$T/half.conf"
if ghost "$T/half.conf" | grep -q '^error: .*needs RIO'; then ok "ghostd refuses a config without RIO"; else bad "ghostd refuses a config without RIO"; fi
printf 'ENABLED=yes\nRIO=10.0.0.2\nNAME=x\n' >"$T/nodeploy.conf"
if ghost "$T/nodeploy.conf" | grep -q '^error: .*NAME needs DEPLOY'; then ok "ghostd refuses NAME without DEPLOY"; else bad "ghostd refuses NAME without DEPLOY"; fi

# --- 5. catalyst-arc-run: the robot program at power on ---
autorun() {
	# OpenRC's helpers stood in for, and arc-run by a stub whose `check`
	# passes or fails as $STUB_CHECK says.
	CATALYST_ARC_DIR="$1" STUB_CHECK="$2" sh -c '
		einfo() { echo "info: $*"; }; eerror() { echo "error: $*"; }
		logger() { cat >/dev/null; }
		default_start() { echo "run: $command $command_args"; }
		. "$0"
		command="$STUB"
		start' "$OV/etc/init.d/catalyst-arc-run"
}
STUB="$T/arc-run"
printf '#!/bin/sh
[ "$1 $2" = "check --board" ] || exit 9
[ "$STUB_CHECK" = ok ] && exit 0
echo "refused: unsigned"; exit 1
' >"$STUB"
chmod +x "$STUB"
export STUB
A="$T/autorun"
mkdir -p "$A"
if autorun "$A" ok | grep -q '^info: No robot program'; then ok "autorun: no program, clean boot"; else bad "autorun: no program"; fi
echo x >"$A/autorun.arc"
if [ "$(autorun "$A" ok)" = "run: $STUB run $A/autorun.arc" ]; then ok "autorun: starts arc-run run"; else bad "autorun: starts"; autorun "$A" ok; fi
if out=$(autorun "$A" no); then bad "autorun: a refused program should fail to start"; else
	if echo "$out" | grep -q 'refused: unsigned' && ! echo "$out" | grep -q '^run:'; then
		ok "autorun: a refused program is reported, not started"
	else
		bad "autorun: refused"; echo "$out"
	fi
fi
touch "$A/autorun.off"
if autorun "$A" ok | grep -q '^info: The robot program is switched off'; then ok "autorun: autorun.off"; else bad "autorun: autorun.off"; fi

# --- 6. catalyst-telemetryd: on by default, read-only settings, no injection ---
tele() {
	CATALYST_TELEMETRYD_CONF="$1" sh -c '
		einfo() { echo "info: $*"; }; eerror() { echo "error: $*"; }
		default_start() { echo "run: $command $command_args"; }
		. "$0"; start' "$OV/etc/init.d/catalyst-telemetryd"
}
want="run: /usr/bin/env TELEMETRYD_BIND=0.0.0.0 TELEMETRYD_PORT=5805 TELEMETRYD_CAN=can0 TELEMETRYD_IMU=auto TELEMETRYD_BENCH=0 TELEMETRYD_MAX_CLIENTS=4 /usr/bin/telemetryd"
if [ "$(tele "$T/none.conf")" = "$want" ]; then ok "telemetryd on by default"; else bad "telemetryd on by default"; tele "$T/none.conf"; fi
if [ "$(tele "$OV/etc/catalyst/telemetryd.conf.example")" = "$want" ]; then
	ok "telemetryd example as shipped = the defaults"
else
	bad "telemetryd example as shipped = the defaults"; tele "$OV/etc/catalyst/telemetryd.conf.example"
fi
printf 'ENABLED=no\n' >"$T/t-off.conf"
if tele "$T/t-off.conf" | grep -q '^info: telemetryd is off'; then ok "telemetryd ENABLED=no"; else bad "telemetryd ENABLED=no"; fi
printf 'PORT=5806\nCAN=\nBENCH=yes\nFLOW=/dev/spidev1.1\nFLOW_SIGN=-1\n' >"$T/t-on.conf"
want="run: /usr/bin/env TELEMETRYD_BIND=0.0.0.0 TELEMETRYD_PORT=5806 TELEMETRYD_CAN= TELEMETRYD_IMU=auto TELEMETRYD_BENCH=1 TELEMETRYD_MAX_CLIENTS=4 TELEMETRYD_FLOW=/dev/spidev1.1 TELEMETRYD_FLOW_SIGN=-1 /usr/bin/telemetryd"
if [ "$(tele "$T/t-on.conf")" = "$want" ]; then ok "telemetryd settings from its config"; else bad "telemetryd settings from its config"; tele "$T/t-on.conf"; fi
for v in 'PORT="5805;reboot"' 'CAN="can0 /bin/sh"' "IMU='\$(id)'"; do
	printf '%s\n' "$v" >"$T/t-bad.conf"
	if out=$(tele "$T/t-bad.conf"); then bad "telemetryd should refuse $v"; else
		echo "$out" | grep -q '^error: .*characters it may not' && ok "telemetryd refuses $v" || bad "telemetryd refuses $v ($out)"
	fi
done

# --- 7. catalyst-can: auto by default, the prober for fixed rates, nothing for off ---
mkdir -p "$T/sysnet/can0"
printf '#!/bin/sh\necho "probe $*"\n[ -z "$PROBE_RC" ] || exit "$PROBE_RC"\n' >"$T/probe"
chmod +x "$T/probe"
canrc() {
	# OpenRC's helpers, stood in for; `ip` prints what it would do.
	CATALYST_CAN_CONF="$1" CATALYST_CAN_SYSNET="${2:-$T/sysnet}" CATALYST_CAN_PROBE="${3:-$T/probe}" sh -c '
		einfo() { echo "info: $*"; }; ewarn() { echo "warn: $*"; }; ebegin() { echo "begin: $*"; }
		eend() { echo "end: $*"; }; ip() { echo "ip $*"; }
		default_start() { echo "daemon: $command $command_args"; }
		. "$0"; start' "$OV/etc/init.d/catalyst-can"
}
args="--iface can0 --config"
if canrc "$T/none" | grep -qx "daemon: $T/probe $args $T/none --state /run/catalyst/can"; then
	ok "catalyst-can: no config is auto"
else
	bad "catalyst-can: no config is auto"; canrc "$T/none"
fi
printf '# robot bus\nauto\n' >"$T/c-auto"
if canrc "$T/c-auto" | grep -q '^daemon: '; then ok "catalyst-can: auto"; else bad "catalyst-can: auto"; canrc "$T/c-auto"; fi
echo off >"$T/c-off"
out=$(canrc "$T/c-off")
if echo "$out" | grep -qx 'ip link set can0 down' && ! echo "$out" | grep -q -e '^daemon' -e '^probe'; then
	ok "catalyst-can: off"
else
	bad "catalyst-can: off"; echo "$out"
fi
echo "1000000 5000000" >"$T/c-fd"
out=$(canrc "$T/c-fd")
if echo "$out" | grep -qx "probe $args $T/c-fd --state /run/catalyst/can --apply" && ! echo "$out" | grep -q '^daemon'; then
	ok "catalyst-can: fixed rates are applied, not probed"
else
	bad "catalyst-can: fixed rates"; echo "$out"
fi
PROBE_RC=2
export PROBE_RC
out=$(canrc "$T/c-fd")
unset PROBE_RC
if echo "$out" | grep -q '^daemon: '; then ok "catalyst-can: rates the prober refuses fall back to auto"; else bad "catalyst-can: refused rates"; echo "$out"; fi
echo "fast please" >"$T/c-bad"
out=$(canrc "$T/c-bad")
if echo "$out" | grep -q "^warn: .*using auto" && echo "$out" | grep -q '^daemon: '; then
	ok "catalyst-can: an unreadable config is auto"
else
	bad "catalyst-can: unreadable config"; echo "$out"
fi
out=$(canrc "$T/none" "$T/nosysnet" || true)
if echo "$out" | grep -q "^end: 1 CAN: there is no can0" && ! echo "$out" | grep -q '^daemon'; then
	ok "catalyst-can: no can0"
else
	bad "catalyst-can: no can0"; echo "$out"
fi
out=$(canrc "$T/none" "$T/sysnet" "$T/missing" || true)
if echo "$out" | grep -q 'listen-only on' && ! echo "$out" | grep -q '^daemon'; then
	ok "catalyst-can: without the prober, listen-only"
else
	bad "catalyst-can: without the prober"; echo "$out"
fi

# --- 8. catalyst-perf: the CPU's clock at boot ---
P="$T/perf"
POL="$P/sys/devices/system/cpu/cpu0/cpufreq"
perf_board() {
	rm -rf "$P"
	mkdir -p "$POL" "$P/sys/devices/system/cpu/cpufreq" "$P/proc/irq/24" "$P/proc/irq/31" "$P/proc/irq/9" \
		"$P/proc/sys/kernel" "$P/data"
	echo "600000 800000 1008000 1200000 " >"$POL/scaling_available_frequencies"
	echo "1296000 1416000 1512000 " >"$POL/scaling_boost_frequencies"
	echo "ondemand userspace performance" >"$POL/scaling_available_governors"
	echo ondemand >"$POL/scaling_governor"
	echo 1200000 >"$POL/scaling_max_freq"
	echo 0 >"$P/sys/devices/system/cpu/cpufreq/boost"
	printf 'processor\t: 0\nSerial\t\t: ab12cd34\n' >"$P/proc/cpuinfo"
	echo 7 >"$P/proc/irq/default_smp_affinity"
	for i in 24 31; do echo 0-2 >"$P/proc/irq/$i/smp_affinity_list"; done
	echo 950000 >"$P/proc/sys/kernel/sched_rt_runtime_us"
}
# perf CONF: runs catalyst-perf's start with OpenRC's helpers stood in for.
perf() {
	CATALYST_PERF_ROOT="$P" CATALYST_CPU_CONF="$1" CATALYST_CPU_MARKER="$P/data/run" \
		CATALYST_CPUS_LIB="$OV/usr/lib/catalyst/cpus.sh" CATALYST_CPUS_CONF="$OV/etc/catalyst/cpus.conf" \
		CATALYST_CPUS_LOCAL="$P/none" sh -c '
		einfo() { echo "info: $*"; }; ewarn() { echo "warn: $*"; }
		. "$0"; start' "$OV/etc/init.d/catalyst-perf"
}
# perf_is MAX BOOST GOVERNOR: what cpufreq was left at.
perf_is() {
	[ "$(cat "$POL/scaling_max_freq")" = "$1" ] && [ "$(cat "$P/sys/devices/system/cpu/cpufreq/boost")" = "$2" ] &&
		[ "$(cat "$POL/scaling_governor")" = "$3" ]
}
perf_board
out=$(perf "$P/data/none.conf")
if perf_is 1200000 0 performance && echo "$out" | grep -qx 'info: CPU: performance, up to 1200 MHz (boot cap: not qualified)'; then
	ok "catalyst-perf: not qualified, the boot cap"
else
	bad "catalyst-perf: not qualified"; echo "$out"
fi
if [ "$(cat "$P/proc/irq/24/smp_affinity_list")|$(cat "$P/proc/irq/31/smp_affinity_list")|$(cat "$P/proc/irq/default_smp_affinity")" = "0|0|1" ] &&
	echo "$out" | grep -qx 'info: CPU: 2 interrupts on CPU 0'; then
	ok "catalyst-perf: interrupts on core 0"
else
	bad "catalyst-perf: interrupts"; echo "$out"
fi
printf 'SERIAL=ab12cd34\nQUALIFIED_KHZ=1416000\nMAX=auto\nGOVERNOR=performance\n' >"$P/data/q.conf"
out=$(perf "$P/data/q.conf")
if perf_is 1416000 1 performance && ! echo "$out" | grep -q '^warn'; then
	ok "catalyst-perf: the qualified maximum, boost on"
else
	bad "catalyst-perf: qualified"; echo "$out"
fi
# Back down: the maximum first, then boost off.
out=$(perf "$P/data/none.conf")
if perf_is 1200000 0 performance; then ok "catalyst-perf: back to the boot cap"; else bad "catalyst-perf: back down"; echo "$out"; fi
sed 's/^SERIAL=.*/SERIAL=ffff0000/' "$P/data/q.conf" >"$P/data/other.conf"
out=$(perf "$P/data/other.conf")
if perf_is 1200000 0 performance && echo "$out" | grep -q '^warn: .*another chip'; then
	ok "catalyst-perf: another chip's qualification is not used"
else
	bad "catalyst-perf: another chip"; echo "$out"
fi
echo STEP_KHZ=1512000 >"$P/data/run"
out=$(perf "$P/data/q.conf")
rm -f "$P/data/run"
if perf_is 1200000 0 performance && echo "$out" | grep -q '^warn: .*without finishing'; then
	ok "catalyst-perf: an unfinished qualification keeps the boot cap"
else
	bad "catalyst-perf: unfinished"; echo "$out"
fi
printf 'SERIAL=ab12cd34\nQUALIFIED_KHZ=1416000\nMAX=1512000\n' >"$P/data/over.conf"
out=$(perf "$P/data/over.conf")
if perf_is 1416000 1 performance && echo "$out" | grep -q '^warn: .*UNQUALIFIED'; then
	ok "catalyst-perf: MAX above the qualification is capped"
else
	bad "catalyst-perf: MAX capped"; echo "$out"
fi
echo UNQUALIFIED=yes >>"$P/data/over.conf"
out=$(perf "$P/data/over.conf")
if perf_is 1512000 1 performance; then ok "catalyst-perf: UNQUALIFIED=yes allows it"; else bad "catalyst-perf: UNQUALIFIED"; echo "$out"; fi
printf 'SERIAL=ab12cd34\nQUALIFIED_KHZ=1416000\nMAX=1008000\nGOVERNOR=ondemand\n' >"$P/data/low.conf"
out=$(perf "$P/data/low.conf")
if perf_is 1008000 0 ondemand; then ok "catalyst-perf: a lower MAX and ondemand"; else bad "catalyst-perf: lower MAX"; echo "$out"; fi
printf 'QUALIFIED_KHZ=1416000\nMAX=1350000\nGOVERNOR=schedutil\n' >"$P/data/odd.conf"
out=$(perf "$P/data/odd.conf")
if perf_is 1200000 0 performance && echo "$out" | grep -q '^warn: CPU: governor schedutil is not available' &&
	echo "$out" | grep -q '^warn: CPU: 1350 MHz is not a frequency'; then
	ok "catalyst-perf: an unknown frequency and governor fall back"
else
	bad "catalyst-perf: fallbacks"; echo "$out"
fi
printf 'QUALIFIED_KHZ=1416000\nMAX=$(touch %s)\nGOVERNOR=`id`\n' "$T/pwned" >"$P/data/evil.conf"
out=$(perf "$P/data/evil.conf")
if [ ! -e "$T/pwned" ] && perf_is 1416000 1 performance && echo "$out" | grep -q 'characters it may not'; then
	ok "catalyst-perf: nothing in cpu.conf runs"
else
	bad "catalyst-perf: cpu.conf injection"; echo "$out"
fi
echo 0 >"$P/proc/sys/kernel/sched_rt_runtime_us"
perf "$P/data/none.conf" >/dev/null
if [ "$(cat "$P/proc/sys/kernel/sched_rt_runtime_us")" = 950000 ]; then ok "catalyst-perf: real-time time restored"; else bad "catalyst-perf: sched_rt_runtime_us"; fi
rm -rf "$POL"
out=$(perf "$P/data/q.conf")
rc=$?
if [ $rc -eq 0 ] && echo "$out" | grep -q '^warn: CPU: no cpufreq'; then ok "catalyst-perf: no cpufreq, no failure"; else bad "catalyst-perf: no cpufreq"; echo "$out"; fi

# --- 9. the core plan: ghostd on core 1 at SCHED_FIFO, telemetryd off it ---
printf '#!/bin/sh\n' >"$T/taskset"
printf '#!/bin/sh\n' >"$T/chrt"
chmod +x "$T/taskset" "$T/chrt"
# plan CMD...: CMD with the core plan's files and stand-ins for taskset and
# chrt ($LOCAL, $TASKSET and $CHRT change them).
plan() (
	export CATALYST_CPUS_LIB="$OV/usr/lib/catalyst/cpus.sh" CATALYST_CPUS_CONF="$OV/etc/catalyst/cpus.conf" \
		CATALYST_CPUS_LOCAL="${LOCAL:-$T/none}" CATALYST_TASKSET="${TASKSET:-$T/taskset}" CATALYST_CHRT="${CHRT:-$T/chrt}"
	"$@"
)
want="run: $T/taskset -c 1 $T/chrt -f 50 /usr/bin/ghostd run --rio 10.58.5.2 --base Ghost/Rebuilt --flow /dev/spidev1.1 --flow-cpm 4000 --flow-rotate 0 --flow-mirror no --flow-offset 0.0,0.0 --flow-sign +1 --imu x,y,z --imu-hz 208"
if [ "$(plan ghost "$T/on.conf")" = "$want" ]; then ok "core plan: ghostd on core 1, SCHED_FIFO 50"; else bad "core plan: ghostd"; plan ghost "$T/on.conf"; fi
want="run: $T/taskset -c 0,2 /usr/bin/env TELEMETRYD_BIND=0.0.0.0 TELEMETRYD_PORT=5805 TELEMETRYD_CAN=can0 TELEMETRYD_IMU=auto TELEMETRYD_BENCH=0 TELEMETRYD_MAX_CLIENTS=4 /usr/bin/telemetryd"
if [ "$(plan tele "$T/none.conf")" = "$want" ]; then ok "core plan: telemetryd on cores 0 and 2"; else bad "core plan: telemetryd"; plan tele "$T/none.conf"; fi
printf 'CATALYST_RT_CPUS=2\nCATALYST_RT_PRIO=70\n' >"$T/cpus-local"
got=$(LOCAL="$T/cpus-local"; plan ghost "$T/on.conf" | cut -d' ' -f1-8)
if [ "$got" = "run: $T/taskset -c 2 $T/chrt -f 70 /usr/bin/ghostd" ]; then
	ok "core plan: /data/catalyst/cpus.conf overrides"
else
	bad "core plan: local override: $got"
fi
printf 'CATALYST_RT_CPUS="1;reboot"\nCATALYST_RT_PRIO=500\nCATALYST_JOBS_CPUS=1-\n' >"$T/cpus-bad"
got=$(LOCAL="$T/cpus-bad"; plan ghost "$T/on.conf" | cut -d' ' -f1-8)
jobs=$(LOCAL="$T/cpus-bad"; plan sh -c '. "$CATALYST_CPUS_LIB"; cpus_get JOBS_CPUS 2')
if [ "$got" = "run: $T/taskset -c 1 $T/chrt -f 50 /usr/bin/ghostd" ] && [ "$jobs" = 2 ]; then
	ok "core plan: bad values are ignored"
else
	bad "core plan: bad values ($got | $jobs)"
fi
if [ "$(plan sh -c '. "$CATALYST_CPUS_LIB"; cpus_get JOBS_CPUS 9')" = 2 ]; then ok "core plan: jobs on core 2"; else bad "core plan: jobs"; fi
printf 'CATALYST_CPU_PLAN=off\n' >"$T/cpus-off"
got=$(LOCAL="$T/cpus-off"; plan ghost "$T/on.conf" | cut -d' ' -f1-5)
if [ "$got" = "run: $T/chrt -f 50 /usr/bin/ghostd" ]; then
	ok "core plan: off pins nothing, ghostd still SCHED_FIFO"
else
	bad "core plan: off: $got"
fi
got=$(TASKSET="$T/missing"; CHRT="$T/missing"; plan ghost "$T/on.conf" | cut -d' ' -f1-3)
if [ "$got" = "run: /usr/bin/ghostd run" ]; then ok "core plan: without taskset and chrt, unpinned"; else bad "core plan: no taskset: $got"; fi

# --- 10. catalyst-arc-jobs: needs a robot address, follows the core plan ---
jobsrc() {
	# $1 config, $2 robot file, $3 cpus.conf, $4 cpus.sh (missing: none).
	CATALYST_ARC_JOBS_CONF="$1" CATALYST_ROBOT_FILE="$2" CATALYST_CPUS_CONF="$3" CATALYST_CPUS_SH="${4:-$T/no-cpus.sh}" sh -c '
		einfo() { echo "info: $*"; }; eerror() { echo "error: $*"; }
		default_start() { echo "run: $command $command_args"; }
		. "$0"; start' "$OV/etc/init.d/catalyst-arc-jobs"
}
J="--can can0 --logs /data/catalyst/logs --queue 16 --log-total-mb 1024 --log-cap-mb 256 --pose-topic /Catalyst/Ghost/Rebuilt/Pose"
if jobsrc "$T/none.conf" "$T/norobot" "$T/nocpus" | grep -q '^info: arc-jobs has no robot address'; then
	ok "arc-jobs off without a robot address"
else
	bad "arc-jobs off without a robot address"
fi
echo 5805 >"$T/robot"
want="run: /usr/bin/arc-jobs serve --rio 10.58.5.2 --cpus 2 $J"
if [ "$(jobsrc "$T/none.conf" "$T/robot" "$T/nocpus")" = "$want" ]; then ok "arc-jobs: the team gives the robot"; else bad "arc-jobs: team"; jobsrc "$T/none.conf" "$T/robot" "$T/nocpus"; fi
if [ "$(jobsrc "$OV/etc/catalyst/arc-jobs.conf.example" "$T/robot" "$T/nocpus")" = "$want" ]; then
	ok "arc-jobs example as shipped = the defaults"
else
	bad "arc-jobs example as shipped = the defaults"; jobsrc "$OV/etc/catalyst/arc-jobs.conf.example" "$T/robot" "$T/nocpus"
fi
echo 10.12.34.78 >"$T/robot-ip"
if jobsrc "$T/none.conf" "$T/robot-ip" "$T/nocpus" | grep -q -- '--rio 10.12.34.2 '; then ok "arc-jobs: a 10.TE.AM.x address gives .2"; else bad "arc-jobs: 10.TE.AM.x"; fi
printf 'CATALYST_JOBS_CPUS="1-2"\n' >"$T/cpus.conf"
if jobsrc "$T/none.conf" "$T/robot" "$T/cpus.conf" | grep -q -- '--cpus 1-2 '; then ok "arc-jobs: cores from cpus.conf"; else bad "arc-jobs: cpus.conf"; fi
printf 'ENABLED=no\n' >"$T/j-off.conf"
if jobsrc "$T/j-off.conf" "$T/robot" "$T/nocpus" | grep -q '^info: arc-jobs is off'; then ok "arc-jobs ENABLED=no"; else bad "arc-jobs ENABLED=no"; fi
printf 'RIO=roborio-5805-frc.local\nCPUS=1,2\nWORKERS=2\nCAN=none\nPOSE_TOPIC=\n' >"$T/j-on.conf"
want="run: /usr/bin/arc-jobs serve --rio roborio-5805-frc.local --cpus 1,2 --can none --logs /data/catalyst/logs --workers 2 --queue 16 --log-total-mb 1024 --log-cap-mb 256 --pose-topic none"
if [ "$(jobsrc "$T/j-on.conf" "$T/norobot" "$T/nocpus")" = "$want" ]; then ok "arc-jobs settings from its config"; else bad "arc-jobs settings"; jobsrc "$T/j-on.conf" "$T/norobot" "$T/nocpus"; fi
for v in 'RIO="10.0.0.2;reboot"' 'CPUS="2 --rio x"' "LOGS='\$(id)'" 'QUEUE="1|sh"'; do
	printf 'RIO=10.0.0.2\n%s\n' "$v" >"$T/j-bad.conf"
	if out=$(jobsrc "$T/j-bad.conf" "$T/norobot" "$T/nocpus"); then bad "arc-jobs should refuse $v"; else
		echo "$out" | grep -q '^error: .*characters it may not' && ok "arc-jobs refuses $v" || bad "arc-jobs refuses $v ($out)"
	fi
done
printf 'CATALYST_JOBS_CPUS=2;reboot\n' >"$T/cpus-bad.conf"
if out=$(jobsrc "$T/none.conf" "$T/robot" "$T/cpus-bad.conf"); then bad "arc-jobs should refuse a bad cpus.conf"; else ok "arc-jobs refuses a bad cpus.conf"; fi
echo '5805; reboot' >"$T/robot-bad"
if jobsrc "$T/none.conf" "$T/robot-bad" "$T/nocpus" | grep -q '^info: arc-jobs has no robot address'; then ok "arc-jobs ignores a robot file it cannot use"; else bad "arc-jobs: bad robot file"; fi
# With the core plan's cpus.sh (a stand-in here): its cores, and its taskset wrapper.
printf 'cpus_get() { [ "$1" = CPU_PLAN ] && echo "${PLAN:-on}" || echo 2; }\ncpus_wrap() { command_args="-c 2 $command $command_args"; command=/usr/bin/taskset; }\n' >"$T/cpus.sh"
want="run: /usr/bin/taskset -c 2 /usr/bin/arc-jobs serve --rio 10.58.5.2 --cpus 2 $J"
if [ "$(jobsrc "$T/none.conf" "$T/robot" "$T/nocpus" "$T/cpus.sh")" = "$want" ]; then ok "arc-jobs follows the core plan's cpus.sh"; else bad "arc-jobs: cpus.sh"; jobsrc "$T/none.conf" "$T/robot" "$T/nocpus" "$T/cpus.sh"; fi
export PLAN=off
if jobsrc "$T/none.conf" "$T/robot" "$T/nocpus" "$T/cpus.sh" | grep -q -- '--cpus'; then bad "arc-jobs: plan off still pins"; else ok "arc-jobs: core plan off, not pinned"; fi
unset PLAN
# With the real cpus.sh and the shipped cpus.conf: core 2, by taskset and by --cpus.
printf '#!/bin/sh\n' >"$T/taskset"; chmod +x "$T/taskset"
want="run: $T/taskset -c 2 /usr/bin/arc-jobs serve --rio 10.58.5.2 --cpus 2 $J"
got=$(CATALYST_CPUS_LOCAL="$T/nolocal" CATALYST_TASKSET="$T/taskset" \
	jobsrc "$T/none.conf" "$T/robot" "$OV/etc/catalyst/cpus.conf" "$OV/usr/lib/catalyst/cpus.sh")
if [ "$got" = "$want" ]; then ok "arc-jobs with the real core plan: core 2"; else bad "arc-jobs real core plan: $got"; fi

# --- 11. catalyst-nt-web and catalyst-demo: at boot, configurable, off core 1 ---
PB="$HERE/os/board/catalyst-arc/post-build.sh"
for svc in catalyst-nt-web catalyst-demo; do
	if [ -f "$OV/etc/init.d/$svc" ] && head -n 1 "$OV/etc/init.d/$svc" | grep -q '^#!/sbin/openrc-run'; then
		ok "$svc: an OpenRC script"
	else
		bad "$svc: no OpenRC script"
	fi
	# post-build makes it executable and links it (it deletes unlinked scripts).
	if grep -q "etc/init.d/$svc " "$PB" && grep -qx "link default $svc" "$PB"; then
		ok "$svc: made executable and started at boot by post-build"
	else
		bad "$svc: post-build must chmod and link it"
	fi
	if [ "$(cd "$HERE" && git ls-files -s "os/board/catalyst-arc/rootfs-overlay/etc/init.d/$svc" 2>/dev/null | cut -c1-6)" = 100755 ]; then
		ok "$svc: executable in git"
	elif ! git -C "$HERE" ls-files --error-unmatch "os/board/catalyst-arc/rootfs-overlay/etc/init.d/$svc" >/dev/null 2>&1; then
		ok "$svc: not committed yet (post-build sets 0755)"
	else
		bad "$svc: not executable in git"
	fi
done
if [ "$(sed -n '/^link default catalyst-nt-web$/=' "$PB")" -lt "$(sed -n '/^link default catalyst-demo$/=' "$PB")" ] \
	&& grep -q 'need catalyst-early catalyst-nt-web' "$OV/etc/init.d/catalyst-demo"; then
	ok "catalyst-demo needs and follows catalyst-nt-web"
else
	bad "catalyst-demo should need catalyst-nt-web"
fi
ntweb() {
	CATALYST_NT_WEB_CONF="$1" CATALYST_CPUS_LIB="${2:-$T/no-cpus.sh}" sh -c '
		einfo() { echo "info: $*"; }; eerror() { echo "error: $*"; }
		default_start() { echo "run: $command $command_args nice=$SSD_NICELEVEL"; }
		. "$0"; start' "$OV/etc/init.d/catalyst-nt-web"
}
want="run: /usr/bin/env NTWEB_BIND=0.0.0.0 NTWEB_NT_PORT=5810 NTWEB_WEB_PORT=5806 NTWEB_PREFIX=/Catalyst/Demo/ NTWEB_MAX_WEB=4 /usr/bin/nt-web nice=10"
if [ "$(ntweb "$T/none.conf")" = "$want" ]; then ok "nt-web on by default, NT4 on 5810, the page on 5806"; else bad "nt-web defaults"; ntweb "$T/none.conf"; fi
if [ "$(ntweb "$OV/etc/catalyst/nt-web.conf.example")" = "$want" ]; then
	ok "nt-web example as shipped = the defaults"
else
	bad "nt-web example as shipped = the defaults"; ntweb "$OV/etc/catalyst/nt-web.conf.example"
fi
printf 'ENABLED=no\n' >"$T/n-off.conf"
if ntweb "$T/n-off.conf" | grep -q '^info: nt-web is off'; then ok "nt-web ENABLED=no"; else bad "nt-web ENABLED=no"; fi
printf 'WEB_PORT=5808\nBIND=10.58.5.11\n' >"$T/n-on.conf"
if ntweb "$T/n-on.conf" | grep -q 'NTWEB_BIND=10.58.5.11 NTWEB_NT_PORT=5810 NTWEB_WEB_PORT=5808 '; then ok "nt-web settings from its config"; else bad "nt-web settings"; ntweb "$T/n-on.conf"; fi
for v in 'WEB_PORT="5806;reboot"' "PREFIX='\$(id)'" 'BIND="0.0.0.0 /bin/sh"'; do
	printf '%s\n' "$v" >"$T/n-bad.conf"
	if out=$(ntweb "$T/n-bad.conf"); then bad "nt-web should refuse $v"; else
		echo "$out" | grep -q '^error: .*characters it may not' && ok "nt-web refuses $v" || bad "nt-web refuses $v ($out)"
	fi
done
demo() {
	CATALYST_DEMO_CONF="$1" CATALYST_CPUS_LIB="${2:-$T/no-cpus.sh}" sh -c '
		einfo() { echo "info: $*"; }; eerror() { echo "error: $*"; }
		default_start() { echo "run: $command $command_args nice=$SSD_NICELEVEL"; }
		. "$0"; start' "$OV/etc/init.d/catalyst-demo"
}
want="run: /usr/bin/catalyst-demo 127.0.0.1:5810 --bench-after 30 --bench-every 600 nice=10"
if [ "$(demo "$T/none.conf")" = "$want" ]; then ok "catalyst-demo on by default: the board's server, benchmarks every 10 min"; else bad "catalyst-demo defaults"; demo "$T/none.conf"; fi
if [ "$(demo "$OV/etc/catalyst/demo.conf.example")" = "$want" ]; then
	ok "catalyst-demo example as shipped = the defaults"
else
	bad "catalyst-demo example as shipped = the defaults"; demo "$OV/etc/catalyst/demo.conf.example"
fi
printf 'ENABLED=no\n' >"$T/d-off.conf"
if demo "$T/d-off.conf" | grep -q '^info: catalyst-demo is off'; then ok "catalyst-demo ENABLED=no"; else bad "catalyst-demo ENABLED=no"; fi
printf 'SERVER=10.58.5.2\nBENCH_EVERY=0\n' >"$T/d-on.conf"
if [ "$(demo "$T/d-on.conf")" = "run: /usr/bin/catalyst-demo 10.58.5.2 --bench-after 30 --bench-every 0 nice=10" ]; then
	ok "catalyst-demo settings from its config"
else
	bad "catalyst-demo settings"; demo "$T/d-on.conf"
fi
printf 'FLOW=/dev/spidev1.1\nFLOW_AXES=-y,x\nFLOW_OFFSET=0.1,-0.05\nTAGS=10.58.5.2\n' >"$T/d-aid.conf"
if [ "$(demo "$T/d-aid.conf")" = "run: /usr/bin/catalyst-demo 127.0.0.1:5810 --bench-after 30 --bench-every 600 --flow /dev/spidev1.1 --flow-axes -y,x --flow-offset 0.1,-0.05 --tags 10.58.5.2 nice=10" ]; then
	ok "catalyst-demo: flow and AprilTags from its config"
else
	bad "catalyst-demo: flow and AprilTags"; demo "$T/d-aid.conf"
fi
for v in 'SERVER="127.0.0.1;reboot"' "BENCH_EVERY='\$(id)'" 'SERVER="a b"' 'TAGS="x;reboot"'; do
	printf '%s\n' "$v" >"$T/d-bad.conf"
	if out=$(demo "$T/d-bad.conf"); then bad "catalyst-demo should refuse $v"; else
		echo "$out" | grep -q '^error: .*characters it may not' && ok "catalyst-demo refuses $v" || bad "catalyst-demo refuses $v ($out)"
	fi
done
got=$(plan ntweb "$T/none.conf" "$OV/usr/lib/catalyst/cpus.sh" | cut -d' ' -f1-4)
if [ "$got" = "run: $T/taskset -c 0,2" ]; then ok "core plan: nt-web on cores 0 and 2"; else bad "core plan: nt-web: $got"; fi
got=$(plan demo "$T/none.conf" "$OV/usr/lib/catalyst/cpus.sh" | cut -d' ' -f1-5)
if [ "$got" = "run: $T/taskset -c 0,2 /usr/bin/catalyst-demo" ]; then ok "core plan: catalyst-demo on cores 0 and 2, off ghostd's core"; else bad "core plan: catalyst-demo: $got"; fi

# --- 12. catalyst-imu: the IMU check and its fallback ---
IMU="$OV/etc/init.d/catalyst-imu"
if grep -q "etc/init.d/catalyst-imu " "$PB" && grep -qx "link default catalyst-imu" "$PB"; then
	ok "catalyst-imu: made executable and started at boot by post-build"
else
	bad "catalyst-imu: post-build must chmod and link it"
fi
if grep -q 'before catalyst-telemetryd catalyst-demo catalyst-ghostd catalyst-arc-run' "$IMU"; then
	ok "catalyst-imu runs before the IMU's readers"
else
	bad "catalyst-imu must run before telemetryd, demo, ghostd and arc-run"
fi
mkdir -p "$T/imubin"
printf '#!/bin/sh\necho "$*" >>"%s/devmem.log"\n[ -n "${IMU_FIX:-}" ] && { mkdir -p "$CATALYST_SYS/bus/iio/devices/iio:device1"; echo lsm6ds3tr-c_accel >"$CATALYST_SYS/bus/iio/devices/iio:device1/name"; }\nexit 0\n' "$T" >"$T/imubin/devmem"
printf '#!/bin/sh\nexit 0\n' >"$T/imubin/modprobe"
printf '#!/bin/sh\nexit 0\n' >"$T/imubin/logger"
chmod +x "$T/imubin/devmem" "$T/imubin/modprobe" "$T/imubin/logger"
imu() { # imu <sys root> [IMU_FIX=1]: run start() with OpenRC's helpers faked
	rm -f "$T/devmem.log"
	env PATH="$T/imubin:$PATH" CATALYST_SYS="$1" IMU_FIX="${2:-}" sh -c '
		ebegin() { :; }; eend() { :; }; ewarn() { :; }
		. "$0"; start' "$IMU"
}
S="$T/imusys"
mkdir -p "$S/bus/spi/devices/spi1.0" "$S/bus/spi/drivers/st_lsm6dsx_spi" "$S/bus/iio/devices/iio:device0"
echo saradc >"$S/bus/iio/devices/iio:device0/name"
mkdir -p "$S/bus/iio/devices/iio:device1"; echo lsm6ds3tr-c_accel >"$S/bus/iio/devices/iio:device1/name"
imu "$S"
if [ ! -e "$T/devmem.log" ]; then ok "catalyst-imu leaves a bound IMU alone"; else bad "catalyst-imu touched a bound IMU"; fi
rm -rf "$S/bus/iio/devices/iio:device1"
imu "$S" 1
if [ "$(cat "$T/devmem.log" 2>/dev/null)" = "0xff9a0830 32 0x30000000" ] \
	&& [ "$(cat "$S/bus/spi/drivers/st_lsm6dsx_spi/bind" 2>/dev/null)" = spi1.0 ]; then
	ok "catalyst-imu opens SPI1's two clock gates and rebinds spi1.0"
else
	bad "catalyst-imu fallback: devmem '$(cat "$T/devmem.log" 2>/dev/null)', bind '$(cat "$S/bus/spi/drivers/st_lsm6dsx_spi/bind" 2>/dev/null)'"
fi
rm -rf "$S/bus/spi/devices/spi1.0" "$S/bus/iio/devices/iio:device1"
imu "$S"
if [ ! -e "$T/devmem.log" ]; then ok "catalyst-imu does nothing without spi1.0"; else bad "catalyst-imu without spi1.0"; fi

# --- 13. catalyst-m0: the A7 side of the M0 link ---
M0S="$OV/etc/init.d/catalyst-m0"
M0MK="$HERE/os/package/catalyst-m0/catalyst-m0.mk"
if head -n 1 "$M0S" 2>/dev/null | grep -q '^#!/sbin/openrc-run'; then ok "catalyst-m0: an OpenRC script"; else bad "catalyst-m0: no OpenRC script"; fi
if grep -q "etc/init.d/catalyst-m0 " "$PB" && grep -qx "link default catalyst-m0" "$PB"; then
	ok "catalyst-m0: made executable and started at boot by post-build"
else
	bad "catalyst-m0: post-build must chmod and link it"
fi
if [ "$(sed -n '/^link default catalyst-late$/=' "$PB")" -lt "$(sed -n '/^link default catalyst-m0$/=' "$PB")" ] \
	&& grep -q 'after catalyst-late' "$M0S"; then
	ok "catalyst-m0 starts after catalyst-late loads the M0"
else
	bad "catalyst-m0 must come after catalyst-late"
fi
if grep -q '^command=/usr/sbin/catalyst-m0$' "$M0S" && grep -q 'TARGET_DIR)/usr/sbin/catalyst-m0' "$M0MK" \
	&& grep -q -- '-p m0-link --bin catalyst-m0' "$M0MK"; then
	ok "catalyst-m0: the service runs the binary the package installs"
else
	bad "catalyst-m0: service command and package install path differ"
fi
if grep -qx 'BR2_PACKAGE_CATALYST_M0=y' "$HERE/os/configs/catalyst_arc_defconfig" \
	&& grep -q 'package/catalyst-m0/Config.in' "$HERE/os/Config.in"; then
	ok "catalyst-m0: in the image by default"
else
	bad "catalyst-m0: not selected in catalyst_arc_defconfig / os/Config.in"
fi
if [ "$(cd "$HERE" && git ls-files -s os/board/catalyst-arc/rootfs-overlay/etc/init.d/catalyst-m0 | cut -c1-6)" = 100755 ]; then
	ok "catalyst-m0: executable in git"
else
	bad "catalyst-m0: not executable in git"
fi
if grep -qx 'CONFIG_RPMSG_CHAR=y' "$HERE/os/board/catalyst-arc/linux.fragment" \
	&& grep -qx 'CONFIG_RPMSG_CTRL=y' "$HERE/os/board/catalyst-arc/linux.fragment"; then
	ok "kernel: rpmsg_char and rpmsg_ctrl built in (/dev/rpmsg_ctrl0, /dev/rpmsgN)"
else
	bad "kernel: catalyst-m0 needs CONFIG_RPMSG_CHAR and CONFIG_RPMSG_CTRL"
fi

echo
if [ "$fail" -eq 0 ]; then echo "test-arc: all passed"; else echo "test-arc: $fail failed"; exit 1; fi
