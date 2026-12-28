#!/bin/sh
# Test and lint the Catalyst Arc's Rust packages on x86 and on armv7 (under
# qemu), the way every Arc change is checked before it is pushed.
#
#   sh scripts/test-arc-crates.sh            from the checkout, on Linux or WSL
#
# Needs Rust with the armv7-unknown-linux-gnueabihf target and clippy,
# gcc-arm-linux-gnueabihf, libc6-dev-armhf-cross and qemu-user. The big PC's
# WSL Ubuntu has all of them. Names the Arc packages with -p, never
# --workspace: the workspace also holds the handheld's desktop crates,
# which need libraries an Arc build machine does not have.
set -e
export PATH="$HOME/.cargo/bin:$PATH"
QEMU=$(command -v qemu-arm || command -v qemu-arm-static)
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=arm-linux-gnueabihf-gcc
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_RUNNER="$QEMU -L /usr/arm-linux-gnueabihf"
export CC_armv7_unknown_linux_gnueabihf=arm-linux-gnueabihf-gcc
cd "$(dirname "$0")/../userland"

P="-p catalyst-ghostd -p flow-sensor -p arc-can -p catalyst-nt -p imu-fusion -p lsm6ds3
   -p ghost-replay -p neon-dsp -p catalyst-arc-runtime -p m0-link -p sensor-merge
   -p traj-smooth -p traj-replan -p recovery -p benchmark -p telemetryd -p arc-cpu -p arc-jobs -p catalyst-ledd -p catalyst-demo
   -p catalyst-nt-web"
LOG=${TMPDIR:-/tmp}/arc-crates
for t in x86_64-unknown-linux-gnu armv7-unknown-linux-gnueabihf; do
	echo "== $t"
	# shellcheck disable=SC2086
	cargo test --locked --release $P --target "$t" >"$LOG.test" 2>&1 || { tail -40 "$LOG.test"; exit 1; }
	grep -E '^test result' "$LOG.test" | awk '{p += $4; f += $6} END {print "passed", p, "failed", f}'
	# shellcheck disable=SC2086
	cargo clippy --locked $P --all-targets --no-deps --target "$t" -- -D warnings >"$LOG.clippy" 2>&1 \
		&& echo "clippy clean" || { tail -20 "$LOG.clippy"; exit 1; }
done
