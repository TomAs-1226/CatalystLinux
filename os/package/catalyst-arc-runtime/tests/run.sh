#!/bin/sh
# The arc runtime's tests, on any Linux or macOS machine with a C compiler:
#
#   sh os/package/catalyst-arc-runtime/tests/run.sh
#
# Builds the interpreter with the board hooks replaced by stub.c (which
# prints what it was asked to do), runs every cases/*.arc and compares its
# output and exit status with cases/*.out (the last line is "exit N"); then
# packs the board's example into a real .arc and runs check and list on it.
# platform.c, the board's own hooks, is compiled too (not run), with every
# warning an error.
set -eu

HERE="$(cd "$(dirname "$0")" && pwd)"
SRC="$HERE/../src"
CC="${CC:-cc}"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

CFLAGS="-std=c99 -Wall -Wextra -Werror -O2"
$CC $CFLAGS -I"$SRC" -o "$T/arc" "$SRC/main.c" "$SRC/arc.c" "$HERE/stub.c"
case "$(uname -s)" in
Linux) $CC $CFLAGS -I"$SRC" -c -o "$T/platform.o" "$SRC/platform.c" ;;
*) echo "(platform.c is Linux-only: not compiled here)" ;;
esac

pass=0
fail=0
tmp_before=$(ls -d /tmp/arc.* 2>/dev/null | wc -l)
for arc in "$HERE"/cases/*.arc; do
	name="$(basename "$arc" .arc)"
	envf="$HERE/cases/$name.env"
	set +e
	if [ -f "$envf" ]; then
		env $(cat "$envf") "$T/arc" run "$arc" >"$T/out" 2>"$T/err"
	else
		"$T/arc" run "$arc" >"$T/out" 2>"$T/err"
	fi
	status=$?
	set -e
	echo "exit $status" >>"$T/out"
	if cmp -s "$T/out" "$HERE/cases/$name.out"; then
		pass=$((pass + 1))
	else
		fail=$((fail + 1))
		echo "FAIL $name"
		diff "$HERE/cases/$name.out" "$T/out" | sed 's/^/    /' || true
		sed 's/^/    stderr: /' "$T/err"
	fi
done

# The board's example, packed as a user would pack it.
EX="$HERE/../../../board/catalyst-arc/examples-arc"
(cd "$EX" && tar -cf - manifest main.arc) | gzip -c >"$T/blink.arc"
check() {
	if "$@" >"$T/out" 2>"$T/err"; then
		pass=$((pass + 1))
	else
		fail=$((fail + 1))
		echo "FAIL: $*"
		sed 's/^/    /' "$T/out" "$T/err"
	fi
}
# The last check's output has a line matching $1.
saw() {
	if grep -q "$1" "$T/out"; then
		pass=$((pass + 1))
	else
		fail=$((fail + 1))
		echo "FAIL: no line '$1' in:"
		sed 's/^/    /' "$T/out"
	fi
}
check "$T/arc" check "$T/blink.arc"
saw '^ok: '
check "$T/arc" list "$T/blink.arc"
saw '^name = '
check env ARC_TEST_TEMP=41000 ARC_TEST_DI1=1 ARC_TEST_DI2=0 "$T/arc" run "$T/blink.arc"
saw '^\[can 0A080400#0000\]$'
saw '^die temp (milliC) = 41000$'
# A package is unpacked in /tmp and removed again.
check test "$(ls -d /tmp/arc.* 2>/dev/null | wc -l)" -eq "$tmp_before"
# Not a package at all.
printf 'not gzip, not a script\001' >"$T/junk.arc"
check sh -c "! '$T/arc' run '$T/junk.arc'"
# A path with a quote and a space in it.
cp "$T/blink.arc" "$T/it's mine.arc"
check "$T/arc" check "$T/it's mine.arc"

echo "arc runtime tests: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
