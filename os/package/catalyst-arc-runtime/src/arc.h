/*
 * arc.h - the Catalyst Arc program-package runtime.
 *
 * An ".arc" program package is a gzipped tar holding a `manifest` (key = value
 * lines) and a `main.arc` script. The runtime (`arc run <file.arc>`) unpacks
 * it, reads the manifest, and executes the script line by line against a small
 * machine: a set of named registers, GPIO pins, sensors, CAN and a log.
 *
 * The instruction language is deliberately tiny and table-driven so a robot
 * program can be written, read and reasoned about without a full toolchain on
 * the board. Each instruction is one line: an upper-case verb, then arguments
 * separated by spaces. Anything after `#` is a comment.
 *
 * The runtime is written in C (no libc beyond what BusyBox's musl gives) so it
 * drops straight into the Catalyst Arc's Buildroot image: no Rust toolchain in
 * the cross build.
 */
#ifndef CATALYST_ARC_H
#define CATALYST_ARC_H

#include <stdint.h>
#include <stddef.h>

#define ARC_NAME_MAX   32   /* a register / pin / sensor name */
#define ARC_LINE_MAX   256  /* one source line, longest */
#define ARC_ARGS_MAX   8    /* most arguments to one instruction */
#define ARC_REGS       16   /* named registers */
#define ARC_STACK      64   /* IF/LOOP nesting depth */

/* A named register: an integer value with an optional name. */
struct arc_reg {
	char name[ARC_NAME_MAX];
	long value;
	int used;
};

/* One decoded source line. */
struct arc_line {
	char verb[ARC_NAME_MAX];       /* the upper-case verb, e.g. "SLEEP" */
	char args[ARC_ARGS_MAX][ARC_NAME_MAX];
	int nargs;
	int lineno;
};

/* The whole machine. */
struct arc_vm {
	struct arc_reg regs[ARC_REGS];
	int nregs;

	/* control-flow stack: the line to return to, and the remaining count. */
	struct { int ret; long count; } stack[ARC_STACK];
	int sp;

	/* script lines, decoded once. */
	struct arc_line *lines;
	int nlines;

	int quiet;          /* suppress PRINT */
	int depth;          /* recursion/loop guard, never grows unbounded */
	long max_steps;     /* bail out after this many instructions */
	long steps;
};

/* Life cycle. */
int  arc_vm_init(struct arc_vm *vm);
void arc_vm_free(struct arc_vm *vm);

/* Decode a raw line into an arc_line; returns 0 on success, -1 on error. */
int  arc_decode(const char *raw, int lineno, struct arc_line *out);

/* Run a decoded program. Returns the process exit code, or -1 on a hard
 * error (message already printed). */
int  arc_run(struct arc_vm *vm);

/* Registers. */
long arc_reg_get(const struct arc_vm *vm, const char *name, int *found);
int  arc_reg_set(struct arc_vm *vm, const char *name, long value);

/* --- platform hooks: the board-specific verbs, overridable per build ---
 * These are what turn the tiny language into a robot controller. Each returns
 * 0 on success, or non-zero with a message printed. */
int arc_gpio_write(const char *pin, int value);
int arc_gpio_read(const char *pin, long *value);
int arc_sleep_ms(long ms);
int arc_sensor_read(const char *sensor, long *value);
int arc_can_send(long id, int fd_frame, const uint8_t *data, size_t len);
int arc_print(const char *text);

#endif /* CATALYST_ARC_H */
