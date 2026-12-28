# The Catalyst Arc's core plan, for the services' init scripts (POSIX sh).
#
#   . /usr/lib/catalyst/cpus.sh
#   cpus_get JOBS_CPUS 2        prints CATALYST_JOBS_CPUS, or 2
#   cpus_wrap rt                ghostd: taskset -c 1 chrt -f 50 <command>
#   cpus_wrap jobs              taskset -c 2 <command>
#   cpus_wrap background        taskset -c 0,2 <command>
#
# cpus_wrap changes $command and $command_args (OpenRC's) in place, so the
# service runs as before, only on its cores. The settings come from
# /etc/catalyst/cpus.conf and then /data/catalyst/cpus.conf; both are read
# with sed, never sourced, and a value that is not a CPU list or a
# priority is ignored (the default stands). Without taskset or chrt that
# part is skipped and the service starts unpinned.

: "${CATALYST_CPUS_CONF:=/etc/catalyst/cpus.conf}"
: "${CATALYST_CPUS_LOCAL:=/data/catalyst/cpus.conf}"
: "${CATALYST_TASKSET:=/usr/bin/taskset}"
: "${CATALYST_CHRT:=/usr/bin/chrt}"

# cpus_get NAME DEFAULT: CATALYST_<NAME> from the files, the last wins.
cpus_get() {
	_v=
	for _f in "$CATALYST_CPUS_CONF" "$CATALYST_CPUS_LOCAL"; do
		[ -r "$_f" ] || continue
		_l=$(sed -n "s/^[[:space:]]*CATALYST_$1=//p" "$_f" | tail -n 1)
		[ -n "$_l" ] && _v=$_l
	done
	_v=$(printf '%s' "$_v" | sed 's/[[:space:]]*#.*//; s/^"\(.*\)"$/\1/; s/[[:space:]]*$//')
	case "$1" in
	*_CPUS)
		printf '%s' "$_v" | grep -Eqx '[0-9]+(-[0-9]+)?(,[0-9]+(-[0-9]+)?)*' || _v=$2
		;;
	RT_PRIO)
		case "$_v" in
		'' | *[!0-9]*) _v=$2 ;;
		*) [ "$_v" -ge 1 ] && [ "$_v" -le 99 ] || _v=$2 ;;
		esac
		;;
	CPU_PLAN)
		case "$_v" in on | off) ;; *) _v=$2 ;; esac
		;;
	esac
	printf '%s\n' "$_v"
}

# cpus_wrap ROLE: runs $command on ROLE's cores (rt also SCHED_FIFO).
cpus_wrap() {
	_prio=
	case "$1" in
	rt) _cpus=$(cpus_get RT_CPUS 1); _prio=$(cpus_get RT_PRIO 50) ;;
	jobs) _cpus=$(cpus_get JOBS_CPUS 2) ;;
	background) _cpus=$(cpus_get BACKGROUND_CPUS 0,2) ;;
	housekeeping) _cpus=$(cpus_get HOUSEKEEPING_CPUS 0) ;;
	*) return 1 ;;
	esac
	[ "$(cpus_get CPU_PLAN on)" = on ] || _cpus=
	if [ -n "$_prio" ] && [ -x "$CATALYST_CHRT" ]; then
		command_args="-f $_prio $command $command_args"
		command=$CATALYST_CHRT
	fi
	if [ -n "$_cpus" ] && [ -x "$CATALYST_TASKSET" ]; then
		command_args="-c $_cpus $command $command_args"
		command=$CATALYST_TASKSET
	fi
	return 0
}
