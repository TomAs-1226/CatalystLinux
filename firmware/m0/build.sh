#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Build the Catalyst Arc Cortex-M0 firmware (RT-Thread + rpmsg-lite).
#
#   firmware/m0/build.sh            fetch the pinned sources if needed, build
#   firmware/m0/build.sh --test     also build and run the host unit tests
#                                   (and the Rust cross-check if cargo is there)
#   firmware/m0/build.sh --test-only   host tests only, no cross compiler needed
#
# Environment:
#   CROSS_COMPILE   toolchain prefix (default arm-none-eabi-; Buildroot passes
#                   $(HOST_DIR)/bin/arm-none-eabi-)
#   OUT             output directory (default firmware/m0/build)
#   DEPS            where pinned sources are fetched (default firmware/m0/.deps)
#   RTTHREAD_DIR    use this RT-Thread tree instead of fetching (Buildroot)
#   RPMSG_LITE_DIR  use this rpmsg-lite tree instead of fetching (Buildroot)
#   HOSTCC          host compiler for the tests (default cc)
#   CARGO           cargo for the Rust cross-check (default: cargo on PATH)
#
# Outputs in $OUT: arc-m0.elf, arc-m0.map, arc-m0.bin (the 32 KiB image the
# loader takes, installed as /lib/firmware/catalyst/arc-m0.bin).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="${OUT:-$HERE/build}"
DEPS="${DEPS:-$HERE/.deps}"
CROSS_COMPILE="${CROSS_COMPILE:-arm-none-eabi-}"
HOSTCC="${HOSTCC:-cc}"

FW_VERSION_STR="1.0.0"
FW_VERSION_HEX="0x010000"

# Pinned upstream sources (README.md, "Sources").
RTT_URL="https://github.com/RT-Thread/rt-thread.git"
RTT_COMMIT="ddf52e2cdd977f14fc04035c88672ac204aec713"   # v5.2.2, Apache-2.0
RL_URL="https://github.com/nxp-mcuxpresso/rpmsg-lite.git"
RL_COMMIT="c0c56dc4e7cf09586196daee41f909e39a948f98"    # v5.6.0, BSD-3-Clause

do_fw=1
do_test=0
case "${1:-}" in
	"") ;;
	--test) do_test=1 ;;
	--test-only) do_fw=0; do_test=1 ;;
	*) echo "usage: $0 [--test|--test-only]" >&2; exit 2 ;;
esac

mkdir -p "$OUT"

# ---- host tests -------------------------------------------------------------
run_tests() {
	local hb="$OUT/host" san=""
	mkdir -p "$hb"
	echo "== host tests ($HOSTCC)"
	if echo 'int main(void){return 0;}' | "$HOSTCC" -x c - -fsanitize=address,undefined -o "$hb/.san" 2>/dev/null; then
		san="-fsanitize=address,undefined -fno-sanitize-recover=all"
	fi
	"$HOSTCC" -std=c11 -O2 -g -Wall -Wextra -Werror $san -I"$HERE/app" \
		"$HERE/tests/test_proto.c" "$HERE/app/proto.c" "$HERE/app/enc.c" -o "$hb/test_proto"
	"$hb/test_proto"
	"$hb/test_proto" --emit "$hb/vectors.txt"
	# m0ctl (the on-board test tool) must at least build cleanly.
	"$HOSTCC" -std=gnu11 -O2 -Wall -Wextra -Werror -I"$HERE/app" \
		"$HERE/tools/m0ctl.c" "$HERE/app/proto.c" -o "$hb/m0ctl"

	local cargo="${CARGO:-$(command -v cargo || true)}"
	if [ -n "$cargo" ]; then
		echo "== cross-check against userland/crates/m0-link ($cargo)"
		CARGO_TARGET_DIR="$hb/xcheck-target" "$cargo" run --quiet --offline \
			--manifest-path "$HERE/tests/xcheck/Cargo.toml" -- "$hb/vectors.txt" \
		|| CARGO_TARGET_DIR="$hb/xcheck-target" "$cargo" run --quiet \
			--manifest-path "$HERE/tests/xcheck/Cargo.toml" -- "$hb/vectors.txt"
	else
		echo "== cross-check SKIPPED: no cargo (set CARGO=...)"
	fi
}

# ---- pinned sources ---------------------------------------------------------
fetch() { # url commit dir [paths to check out...]
	local url="$1" commit="$2" dir="$3"
	shift 3
	if [ -d "$dir/.git" ] && [ "$(git -C "$dir" rev-parse HEAD)" = "$commit" ]; then
		return
	fi
	rm -rf "$dir"
	mkdir -p "$dir"
	git -C "$dir" init -q
	git -C "$dir" remote add origin "$url"
	if [ $# -gt 0 ]; then
		# Only the directories the firmware uses (RT-Thread is ~500 MB whole).
		git -C "$dir" sparse-checkout set --no-cone "$@"
		git -C "$dir" fetch -q --depth 1 --filter=blob:none origin "$commit"
	else
		git -C "$dir" fetch -q --depth 1 origin "$commit"
	fi
	git -C "$dir" checkout -q FETCH_HEAD
	[ "$(git -C "$dir" rev-parse HEAD)" = "$commit" ] || { echo "fetch: $url is not at $commit" >&2; exit 1; }
}

build_fw() {
	local rtt="${RTTHREAD_DIR:-}" rl="${RPMSG_LITE_DIR:-}"
	if [ -z "$rtt" ]; then
		rtt="$DEPS/rt-thread"
		fetch "$RTT_URL" "$RTT_COMMIT" "$rtt" /LICENSE /include/ /src/ /libcpu/arm/cortex-m0/
	fi
	if [ -z "$rl" ]; then rl="$DEPS/rpmsg-lite"; fetch "$RL_URL" "$RL_COMMIT" "$rl"; fi

	local CC="${CROSS_COMPILE}gcc" OBJCOPY="${CROSS_COMPILE}objcopy" NM="${CROSS_COMPILE}nm" SIZE="${CROSS_COMPILE}size"
	echo "== firmware ($("$CC" --version | head -n1))"

	local arch=(-mcpu=cortex-m0 -mthumb -mfloat-abi=soft)
	local common=("${arch[@]}" -std=gnu11 -Os -g -ffunction-sections -fdata-sections
		-fno-common -ffreestanding -fno-builtin-printf -fno-strict-aliasing
		-fno-tree-loop-distribute-patterns
		-ffile-prefix-map="$HERE"=. -ffile-prefix-map="$rtt"=rt-thread -ffile-prefix-map="$rl"=rpmsg-lite
		-DFW_VERSION="$FW_VERSION_HEX" -DFW_BUILD_ID="\"catalyst-arc-m0 $FW_VERSION_STR\""
		-I"$HERE" -I"$HERE/include" -I"$HERE/bsp" -I"$HERE/app" -I"$HERE/rpmsg"
		-I"$rtt/include" -I"$rtt/libcpu/arm/cortex-m0"
		-I"$rl/lib/include" -I"$rl/lib/include/environment/bm")
	local strict=(-Wall -Wextra -Werror -Wno-unused-parameter)

	local ours=(bsp/startup.c bsp/board.c bsp/mbox.c bsp/libc_min.c
		app/app.c app/link.c app/proto.c app/enc.c rpmsg/rpmsg_platform.c)
	local rtt_src=(src/clock.c src/cpu_up.c src/defunct.c src/idle.c src/ipc.c src/irq.c
		src/kservice.c src/object.c src/scheduler_comm.c src/scheduler_up.c src/thread.c
		src/timer.c src/klibc/kstring.c src/klibc/kstdio.c src/klibc/kerrno.c
		src/klibc/rt_vsnprintf_tiny.c libcpu/arm/cortex-m0/cpuport.c)
	local rl_src=(lib/rpmsg_lite/rpmsg_lite.c lib/rpmsg_lite/rpmsg_ns.c lib/virtio/virtqueue.c
		lib/common/llist.c lib/rpmsg_lite/porting/environment/rpmsg_env_bm.c)

	local obj="$OUT/obj" objs=() f o
	rm -rf "$obj"
	mkdir -p "$obj"
	for f in "${ours[@]}"; do
		o="$obj/${f//\//_}.o"; "$CC" "${common[@]}" "${strict[@]}" -c "$HERE/$f" -o "$o"; objs+=("$o")
	done
	for f in "${rtt_src[@]}"; do
		o="$obj/rtt_${f//\//_}.o"; "$CC" "${common[@]}" -w -c "$rtt/$f" -o "$o"; objs+=("$o")
	done
	o="$obj/rtt_context_gcc.o"
	"$CC" "${arch[@]}" -x assembler-with-cpp -I"$HERE" -I"$rtt/include" -c "$rtt/libcpu/arm/cortex-m0/context_gcc.S" -o "$o"
	objs+=("$o")
	for f in "${rl_src[@]}"; do
		o="$obj/rl_${f//\//_}.o"; "$CC" "${common[@]}" -w -c "$rl/$f" -o "$o"; objs+=("$o")
	done

	"$CC" "${arch[@]}" -nostdlib -nostartfiles -Wl,--gc-sections -Wl,--no-warn-rwx-segments \
		-Wl,-Map="$OUT/arc-m0.map" -T "$HERE/link.ld" "${objs[@]}" -lgcc -o "$OUT/arc-m0.elf"
	"$OBJCOPY" -O binary --remove-section=.data_shadow --remove-section=.bss \
		--remove-section=.msp_stack "$OUT/arc-m0.elf" "$OUT/arc-m0.raw"

	sym() { "$NM" "$OUT/arc-m0.elf" | awk -v s="$1" '$3 == s { print "0x" $1 }'; }
	python3 -I "$HERE/tools/mkimage.py" "$OUT/arc-m0.raw" "$OUT/arc-m0.bin" \
		"$(sym __data_start)" "$(sym __data_end)" "$(sym __data_shadow)"

	"$SIZE" "$OUT/arc-m0.elf"
	echo "free for stacks: $(( $(sym __msp_top) - $(sym __msp_bottom) )) bytes of handler stack (needs $(( 0x300 )))"
	sha256sum "$OUT/arc-m0.bin"
}

if [ "$do_test" = 1 ]; then run_tests; fi
if [ "$do_fw" = 1 ]; then build_fw; fi
