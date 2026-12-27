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
 * the board. Each instruction is one line: a verb (any case), then arguments
 * separated by spaces. A "double-quoted" argument keeps its spaces and any
 * `#`. Anything after an unquoted `#` is a comment.
 *
 * Blocks: LOOP and IF open one, END closes the nearest, ELSE splits an IF.
 * They are matched once, before the program runs (arc_link), so a script
 * with a stray END or a GOTO to nowhere is refused by `arc check` and never
 * starts. A GOTO may only jump within its own block: never into or out of a
 * LOOP or IF.
 *
 * The runtime is plain C over musl, so it drops straight into the Catalyst
 * Arc's Buildroot image: no Rust toolchain in the cross build.
 */
#ifndef CATALYST_ARC_H
#define CATALYST_ARC_H

#include <stdint.h>
#include <stddef.h>

#define ARC_NAME_MAX   32   /* a verb or register name */
#define ARC_ARG_MAX    64   /* one argument, quoted text included */
#define ARC_LINE_MAX   256  /* one source line, longest */
#define ARC_ARGS_MAX   10   /* most arguments: CANSEND, an id and 8 bytes, fits */
#define ARC_REGS       16   /* named registers */
#define ARC_STACK      64   /* IF/LOOP nesting depth */

/* A named register: an integer value with a name. */
struct arc_reg {
	char name[ARC_NAME_MAX];
	long value;
	int used;
};

/* One decoded source line. */
struct arc_line {
	char verb[ARC_NAME_MAX];       /* the upper-case verb, e.g. "SLEEP" */
	char args[ARC_ARGS_MAX][ARC_ARG_MAX];
	int nargs;
	unsigned quoted;               /* bit i: args[i] was "quoted" text */
	int lineno;
	/* Filled by arc_link: */
	int match;                     /* LOOP/IF/ELSE: the line of its END */
	int alt;                       /* IF: the line of its ELSE, or -1 */
	int block;                     /* the LOOP/IF this line is inside, or -1 */
};

enum arc_frame_kind { ARC_FRAME_IF = 1, ARC_FRAME_LOOP = 2 };

/* The whole machine. */
struct arc_vm {
	struct arc_reg regs[ARC_REGS];
	int nregs;

	/* control-flow stack: what opened the block, where, and how many more
	 * times a LOOP goes round. */
	struct { int kind; int start; long count; } stack[ARC_STACK];
	int sp;

	/* script lines, decoded once. */
	struct arc_line *lines;
	int nlines;

	int quiet;          /* suppress PRINT */
	long max_steps;     /* bail out after this many instructions (0: never) */
	long steps;
};

/* Life cycle. */
int  arc_vm_init(struct arc_vm *vm);
void arc_vm_free(struct arc_vm *vm);

/* Decode a raw line into an arc_line; returns 0 on success, -1 on error
 * (message printed). A blank or comment line decodes to an empty verb. */
int  arc_decode(const char *raw, int lineno, struct arc_line *out);

/* Split a whole script into lines and decode each into vm->lines. */
int  arc_load(struct arc_vm *vm, const char *src);

/* Check the decoded program and match its blocks: every verb known, its
 * argument count right, LOOP/IF/ELSE/END balanced, every GOTO's label in
 * the same block. Returns the number of problems found (each printed). */
int  arc_link(struct arc_vm *vm);

/* Run a linked program. Returns 0, or -1 on a run-time error (message
 * already printed). */
int  arc_run(struct arc_vm *vm);

/* The number of lines that hold an instruction. */
int  arc_count(const struct arc_vm *vm);

/* Registers. */
long arc_reg_get(const struct arc_vm *vm, const char *name, int *found);
int  arc_reg_set(struct arc_vm *vm, const char *name, long value);

/* --- platform hooks: the board-specific verbs (platform.c on the board, a
 * stub in the tests). Each returns 0 on success, or non-zero with a message
 * printed. */
int arc_gpio_write(const char *pin, int value);
int arc_gpio_read(const char *pin, long *value);
int arc_sleep_ms(long ms);
int arc_sensor_read(const char *sensor, long *value);
int arc_can_send(uint32_t id, int extended, const uint8_t *data, size_t len);

#endif /* CATALYST_ARC_H */
