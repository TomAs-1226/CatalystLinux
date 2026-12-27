#!/bin/sh
# Did every line of the Arc's kernel config fragment take? Kconfig drops a
# symbol it cannot set (a misspelt name, a dependency not met, a driver for
# another chip) without a word, so a fragment can promise a driver the kernel
# never gets. This compares the fragment with the .config the kernel was
# built from and lists each line that did not stick.
#
#   check-arc-kconfig.sh <kernel .config> [fragment]
#
# Exit 0 when every line took, 1 when one did not.
set -eu

CONFIG="${1:?usage: $0 <kernel .config> [fragment]}"
HERE="$(cd "$(dirname "$0")/.." && pwd)"
FRAG="${2:-$HERE/os/board/catalyst-arc/linux.fragment}"

awk -v frag="$FRAG" '
	FNR == NR {
		if (/^CONFIG_[A-Za-z0-9_]+=/) { split($0, kv, "="); have[kv[1]] = substr($0, length(kv[1]) + 2) }
		next
	}
	/^CONFIG_[A-Za-z0-9_]+=/ {
		split($0, kv, "="); want = substr($0, length(kv[1]) + 2); n++
		got = (kv[1] in have) ? have[kv[1]] : "not set"
		if (got != want) { printf "  %s: wants %s, got %s\n", kv[1], want, got; bad++ }
		next
	}
	/^# CONFIG_[A-Za-z0-9_]+ is not set/ {
		n++
		if (($3 in have) && have[$3] != "n") { printf "  %s: wants not set, got %s\n", $3, have[$3]; bad++ }
	}
	END {
		printf "check-arc-kconfig: %d of %d fragment lines took\n", n - bad, n
		exit bad ? 1 : 0
	}
' "$CONFIG" "$FRAG"
