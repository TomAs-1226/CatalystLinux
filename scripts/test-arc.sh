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
#  8. catalyst-arc-jobs: off without a robot address, the address from the team,
#     its arguments from its config and the core plan, unsafe values refused.
# (arc-run, the .arc runtime, is userland/crates/arc-runtime: `cargo test`;
# the CAN prober's decisions are userland/crates/arc-can's `cargo test`.)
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
ok "every script parses"
if command -v shellcheck >/dev/null 2>&1; then
	# openrc-run scripts are sh with a few names defined by OpenRC.
	if shellcheck -s sh -S error "$OV"/etc/init.d/catalyst-can "$OV"/usr/sbin/catalyst-can-set \
		"$OV"/usr/bin/catalyst-status "$OV"/etc/init.d/catalyst-ghostd "$OV"/etc/init.d/catalyst-arc-run \
		"$OV"/etc/init.d/catalyst-telemetryd "$OV"/etc/init.d/catalyst-arc-jobs; then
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
	"$R/sys/bus/iio/devices/iio:device2" "$R/dev" "$R/run/catalyst"
printf 'version=1.8.0-arc\nbuild=1\n' >"$R/etc/catalyst/version"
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
printf 'phase=fixed\nmode=classic\nbitrate=1000000\nlisten_only=no\nsince=5\n' >"$R/run/catalyst/can"

cat >"$T/want" <<'EOF'
version: 1.8.0-arc
uptime: 1234s
load: 0.15 0.10 0.05
temp: 48.2 C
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

# --- 8. catalyst-arc-jobs: needs a robot address, follows the core plan ---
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

echo
if [ "$fail" -eq 0 ]; then echo "test-arc: all passed"; else echo "test-arc: $fail failed"; exit 1; fi
