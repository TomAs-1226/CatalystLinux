/*
 * arc.c - the Catalyst Arc program-package interpreter.
 *
 * The machine is small and the language is line-oriented. See arc.h for the
 * contract. The verbs, in one table, are:
 *
 *   SET    <reg> <expr>        assign an integer to a register
 *   ADD    <reg> <expr>        add to a register
 *   PRINT  <expr>...           print values and "quoted text"
 *   SLEEP  <ms>                pause
 *   GPIO   <pin> <0|1>         write a named GPIO line (STATUS_LED: the LED)
 *   GPIORD <pin> <reg>         read a named GPIO line into a register
 *   SENSOR <name> <reg>        read a sensor into a register (TEMP, IMU_*, VBAT...)
 *   CANSEND <id> <data>...     send a CAN frame; id and data in hex, as
 *                              cansend writes them: "0A080400 01 02" or
 *                              "0A080400 0102" (3 digits: 11-bit id; more,
 *                              or over 7FF: 29-bit; over 8 bytes: CAN FD)
 *   LABEL  <name>              a jump target
 *   GOTO   <name>              jump, within the same block
 *   LOOP   <n>                 begin a loop (n times); END closes it
 *   IF     <a> <op> <b>        begin a conditional; ELSE/END close it
 *   ELSE                       the other half of the nearest IF
 *   END                        close the nearest LOOP / IF
 *   STOP                       end the program
 *
 * An <expr> is a decimal integer or a register name (its value).
 */

#include "arc.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <errno.h>

/* --- the verbs, and how many arguments each takes ------------------------ */

static const struct { const char *verb; int min, max; } arc_verbs[] = {
	{ "SET", 2, 2 },     { "ADD", 2, 2 },    { "PRINT", 0, ARC_ARGS_MAX },
	{ "SLEEP", 1, 1 },   { "GPIO", 2, 2 },   { "GPIORD", 2, 2 },
	{ "SENSOR", 2, 2 },  { "CANSEND", 1, ARC_ARGS_MAX },
	{ "LABEL", 1, 1 },   { "GOTO", 1, 1 },   { "LOOP", 1, 1 },
	{ "IF", 3, 3 },      { "ELSE", 0, 0 },   { "END", 0, 0 },
	{ "STOP", 0, 0 },
};

static int arc_verb_index(const char *v) {
	for (size_t i = 0; i < sizeof arc_verbs / sizeof arc_verbs[0]; i++)
		if (!strcmp(arc_verbs[i].verb, v)) return (int)i;
	return -1;
}

/* --- small helpers ------------------------------------------------------- */

static int arc_is_num(const char *s) {
	if (!*s) return 0;
	if (*s == '-' || *s == '+') s++;
	if (!*s) return 0;
	for (; *s; s++) if (!isdigit((unsigned char)*s)) return 0;
	return 1;
}

/* Resolve an <expr> to a long. 0 on success, -1 on error. */
static int arc_expr(struct arc_vm *vm, const char *s, long *out) {
	int found;
	if (arc_is_num(s)) {
		errno = 0;
		*out = strtol(s, NULL, 10);
		if (errno) { fprintf(stderr, "arc: '%s' is out of range\n", s); return -1; }
		return 0;
	}
	*out = arc_reg_get(vm, s, &found);
	if (found) return 0;
	fprintf(stderr, "arc: unknown value '%s'\n", s);
	return -1;
}

/* A hex number of at most `max`, as cansend writes it (no 0x needed). */
static int arc_hex(const char *s, unsigned long max, unsigned long *out) {
	char *end;
	if (s[0] == '0' && (s[1] == 'x' || s[1] == 'X')) s += 2;
	if (!*s || !isxdigit((unsigned char)*s)) return -1;
	errno = 0;
	*out = strtoul(s, &end, 16);
	if (errno || *end || *out > max) return -1;
	return 0;
}

/* Decode one raw line into a verb + arguments. */
int arc_decode(const char *raw, int lineno, struct arc_line *out) {
	const char *p = raw;

	memset(out, 0, sizeof *out);
	out->lineno = lineno;
	out->match = out->alt = out->block = -1;

	int tok = -1;                 /* -1: the verb, then argument index */
	while (*p) {
		while (*p && isspace((unsigned char)*p)) p++;
		if (!*p || *p == '#') break;

		char buf[ARC_ARG_MAX];
		size_t n = 0;
		int quoted = 0;
		if (*p == '"') {
			quoted = 1;
			p++;
			while (*p && *p != '"') {
				if (n >= sizeof buf - 1) goto too_long;
				buf[n++] = *p++;
			}
			if (*p != '"') {
				fprintf(stderr, "arc:%d: a quote is not closed\n", lineno);
				return -1;
			}
			p++;
		} else {
			while (*p && !isspace((unsigned char)*p) && *p != '#') {
				if (n >= sizeof buf - 1) goto too_long;
				buf[n++] = *p++;
			}
		}
		buf[n] = '\0';

		if (tok < 0) {
			if (quoted || n >= ARC_NAME_MAX) {
				fprintf(stderr, "arc:%d: '%s' is not a verb\n", lineno, buf);
				return -1;
			}
			for (size_t i = 0; i < n; i++)
				out->verb[i] = (char)toupper((unsigned char)buf[i]);
			out->verb[n] = '\0';
		} else {
			if (tok >= ARC_ARGS_MAX) {
				fprintf(stderr, "arc:%d: more than %d arguments\n", lineno, ARC_ARGS_MAX);
				return -1;
			}
			memcpy(out->args[tok], buf, n + 1);
			if (quoted) out->quoted |= 1u << tok;
			out->nargs = tok + 1;
		}
		tok++;
	}
	return 0;

too_long:
	fprintf(stderr, "arc:%d: a word longer than %d characters\n", lineno, ARC_ARG_MAX - 1);
	return -1;
}

int arc_load(struct arc_vm *vm, const char *src) {
	int count = 1;
	for (const char *p = src; *p; p++) if (*p == '\n') count++;

	vm->lines = calloc((size_t)count, sizeof(struct arc_line));
	if (!vm->lines) { fprintf(stderr, "arc: out of memory\n"); return -1; }

	const char *start = src;
	int i = 0, bad = 0;
	while (*start) {
		const char *end = strchr(start, '\n');
		size_t n = end ? (size_t)(end - start) : strlen(start);
		char line[ARC_LINE_MAX];
		if (n >= sizeof line) {
			fprintf(stderr, "arc:%d: line longer than %d characters\n", i + 1, ARC_LINE_MAX - 1);
			bad = 1;
			n = 0;
		}
		memcpy(line, start, n);
		line[n] = '\0';
		if (n && line[n - 1] == '\r') line[n - 1] = '\0';   /* written on Windows */
		if (arc_decode(line, i + 1, &vm->lines[i]) < 0) bad = 1;
		vm->nlines = ++i;
		if (!end) break;
		start = end + 1;
	}
	return bad ? -1 : 0;
}

int arc_vm_init(struct arc_vm *vm) {
	memset(vm, 0, sizeof *vm);
	vm->max_steps = 0;
	return 0;
}

void arc_vm_free(struct arc_vm *vm) {
	free(vm->lines);
	memset(vm, 0, sizeof *vm);
}

int arc_count(const struct arc_vm *vm) {
	int n = 0;
	for (int i = 0; i < vm->nlines; i++) if (vm->lines[i].verb[0]) n++;
	return n;
}

long arc_reg_get(const struct arc_vm *vm, const char *name, int *found) {
	for (int i = 0; i < vm->nregs; i++)
		if (vm->regs[i].used && strcmp(vm->regs[i].name, name) == 0) {
			if (found) *found = 1;
			return vm->regs[i].value;
		}
	if (found) *found = 0;
	return 0;
}

int arc_reg_set(struct arc_vm *vm, const char *name, long value) {
	for (int i = 0; i < vm->nregs; i++)
		if (vm->regs[i].used && strcmp(vm->regs[i].name, name) == 0) {
			vm->regs[i].value = value;
			return 0;
		}
	if (strlen(name) >= ARC_NAME_MAX || arc_is_num(name) || !*name) {
		fprintf(stderr, "arc: '%s' cannot be a register name\n", name);
		return -1;
	}
	if (vm->nregs >= ARC_REGS) { fprintf(stderr, "arc: out of registers (%d)\n", ARC_REGS); return -1; }
	struct arc_reg *r = &vm->regs[vm->nregs++];
	strcpy(r->name, name);
	r->value = value;
	r->used = 1;
	return 0;
}

static int arc_find_label(const struct arc_vm *vm, const char *name) {
	for (int i = 0; i < vm->nlines; i++)
		if (strcmp(vm->lines[i].verb, "LABEL") == 0 && vm->lines[i].nargs >= 1 &&
		    strcmp(vm->lines[i].args[0], name) == 0)
			return i;
	return -1;
}

/* --- linking: match the blocks once, before anything runs ---------------- */

int arc_link(struct arc_vm *vm) {
	int open[ARC_STACK];
	int depth = 0, bad = 0;

	for (int pc = 0; pc < vm->nlines; pc++) {
		struct arc_line *l = &vm->lines[pc];
		if (!l->verb[0]) continue;
		l->block = depth ? open[depth - 1] : -1;

		int v = arc_verb_index(l->verb);
		if (v < 0) {
			fprintf(stderr, "arc:%d: unknown verb '%s'\n", l->lineno, l->verb);
			bad++;
			continue;
		}
		if (l->nargs < arc_verbs[v].min || l->nargs > arc_verbs[v].max) {
			fprintf(stderr, "arc:%d: %s takes %d to %d arguments, not %d\n", l->lineno,
				l->verb, arc_verbs[v].min, arc_verbs[v].max, l->nargs);
			bad++;
		}

		if (!strcmp(l->verb, "LOOP") || !strcmp(l->verb, "IF")) {
			if (depth >= ARC_STACK) {
				fprintf(stderr, "arc:%d: blocks nested deeper than %d\n", l->lineno, ARC_STACK);
				return bad + 1;
			}
			open[depth++] = pc;
		} else if (!strcmp(l->verb, "ELSE")) {
			struct arc_line *o = depth ? &vm->lines[open[depth - 1]] : NULL;
			if (!o || strcmp(o->verb, "IF") || o->alt >= 0) {
				fprintf(stderr, "arc:%d: ELSE without its IF\n", l->lineno);
				bad++;
			} else {
				o->alt = pc;
				l->block = open[depth - 1];
			}
		} else if (!strcmp(l->verb, "END")) {
			if (!depth) {
				fprintf(stderr, "arc:%d: END without LOOP or IF\n", l->lineno);
				bad++;
				continue;
			}
			struct arc_line *o = &vm->lines[open[--depth]];
			o->match = pc;
			if (o->alt >= 0) vm->lines[o->alt].match = pc;
		}
	}
	for (int i = 0; i < depth; i++) {
		fprintf(stderr, "arc:%d: %s is never closed with END\n",
			vm->lines[open[i]].lineno, vm->lines[open[i]].verb);
		bad++;
	}

	/* Every GOTO lands on a label in its own block. */
	for (int pc = 0; pc < vm->nlines; pc++) {
		struct arc_line *l = &vm->lines[pc];
		if (strcmp(l->verb, "GOTO") || l->nargs < 1) continue;
		int t = arc_find_label(vm, l->args[0]);
		if (t < 0) {
			fprintf(stderr, "arc:%d: no label '%s'\n", l->lineno, l->args[0]);
			bad++;
		} else if (vm->lines[t].block != l->block) {
			fprintf(stderr, "arc:%d: GOTO %s jumps into or out of a LOOP/IF\n",
				l->lineno, l->args[0]);
			bad++;
		}
	}
	return bad;
}

/* --- the data verbs ------------------------------------------------------ */

static int op_set(struct arc_vm *vm, struct arc_line *l, int add) {
	long v;
	if (arc_expr(vm, l->args[1], &v)) return -1;
	if (add) {
		int found;
		long cur = arc_reg_get(vm, l->args[0], &found);
		if (!found) { fprintf(stderr, "arc:%d: ADD to unset register '%s'\n", l->lineno, l->args[0]); return -1; }
		v += cur;
	}
	return arc_reg_set(vm, l->args[0], v);
}

static int op_print(struct arc_vm *vm, struct arc_line *l) {
	if (vm->quiet) return 0;
	for (int i = 0; i < l->nargs; i++) {
		if (i) putchar(' ');
		int found = 0;
		long v = 0;
		if (!(l->quoted & (1u << i))) v = arc_reg_get(vm, l->args[i], &found);
		if (found) printf("%ld", v);
		else printf("%s", l->args[i]);
	}
	putchar('\n');
	fflush(stdout);
	return 0;
}

static int op_sleep(struct arc_vm *vm, struct arc_line *l) {
	long ms;
	if (arc_expr(vm, l->args[0], &ms)) return -1;
	if (ms < 0) { fprintf(stderr, "arc:%d: SLEEP %ld: not a time\n", l->lineno, ms); return -1; }
	return arc_sleep_ms(ms);
}

static int op_gpio(struct arc_vm *vm, struct arc_line *l) {
	long v;
	if (arc_expr(vm, l->args[1], &v)) return -1;
	return arc_gpio_write(l->args[0], v != 0);
}

static int op_gpiord(struct arc_vm *vm, struct arc_line *l) {
	long v;
	if (arc_gpio_read(l->args[0], &v)) return -1;
	return arc_reg_set(vm, l->args[1], v);
}

static int op_sensor(struct arc_vm *vm, struct arc_line *l) {
	long v;
	if (arc_sensor_read(l->args[0], &v)) return -1;
	return arc_reg_set(vm, l->args[1], v);
}

/* The data lengths a CAN FD frame can carry. */
static int arc_fd_len_ok(size_t len) {
	static const size_t ok[] = { 12, 16, 20, 24, 32, 48, 64 };
	if (len <= 8) return 1;
	for (size_t i = 0; i < sizeof ok / sizeof ok[0]; i++) if (len == ok[i]) return 1;
	return 0;
}

static int op_cansend(struct arc_vm *vm, struct arc_line *l) {
	unsigned long id, b;
	uint8_t data[64];
	size_t len = 0;
	int found;
	long reg = arc_reg_get(vm, l->args[0], &found);

	if (found) {
		if (reg < 0 || reg > 0x1FFFFFFFL) {
			fprintf(stderr, "arc:%d: CAN id %ld is out of range\n", l->lineno, reg);
			return -1;
		}
		id = (unsigned long)reg;
	} else if (arc_hex(l->args[0], 0x1FFFFFFFUL, &id)) {
		fprintf(stderr, "arc:%d: CAN id '%s' is not hex up to 1FFFFFFF\n", l->lineno, l->args[0]);
		return -1;
	}
	/* Each data word is one or more bytes, two hex digits each: "11 22" and
	 * "1122" are the same two bytes (the second is cansend's way, and the
	 * only way to write a 64-byte CAN FD frame on one line). */
	for (int i = 1; i < l->nargs; i++) {
		const char *w = l->args[i];
		size_t n = strlen(w);
		if (n == 1) n = 2;                      /* "5" is the byte 05 */
		if (n % 2) {
			fprintf(stderr, "arc:%d: CAN data '%s' is not whole bytes\n", l->lineno, w);
			return -1;
		}
		for (size_t k = 0; k < n; k += 2) {
			char byte[3] = { w[k], w[k + 1], '\0' };
			if (strlen(w) == 1) { byte[0] = w[0]; byte[1] = '\0'; }
			if (arc_hex(byte, 0xFF, &b)) {
				fprintf(stderr, "arc:%d: CAN data '%s' is not hex bytes\n", l->lineno, w);
				return -1;
			}
			if (len >= sizeof data) {
				fprintf(stderr, "arc:%d: more than 64 bytes of CAN data\n", l->lineno);
				return -1;
			}
			data[len++] = (uint8_t)b;
		}
	}
	if (!arc_fd_len_ok(len)) {
		fprintf(stderr, "arc:%d: %zu bytes is not a CAN frame length\n", l->lineno, len);
		return -1;
	}
	/* Over 0x7FF only fits a 29-bit id, which is also what FRC devices use;
	 * a short id is sent as 11-bit, as cansend does with three digits. */
	return arc_can_send((uint32_t)id, id > 0x7FF || (!found && strlen(l->args[0]) > 3), data, len);
}

/* --- the main loop -------------------------------------------------------- */

int arc_run(struct arc_vm *vm) {
	vm->steps = 0;
	vm->sp = 0;
	for (int pc = 0; pc < vm->nlines; pc++) {
		struct arc_line *l = &vm->lines[pc];
		if (!l->verb[0]) continue;               /* blank / comment */

		if (vm->max_steps && ++vm->steps > vm->max_steps) {
			fprintf(stderr, "arc: step limit (%ld) hit\n", vm->max_steps);
			return -1;
		}

		if (!strcmp(l->verb, "LABEL")) continue;
		if (!strcmp(l->verb, "STOP")) return 0;

		if (!strcmp(l->verb, "GOTO")) {
			pc = arc_find_label(vm, l->args[0]);  /* linked: it exists */
			continue;
		}

		if (!strcmp(l->verb, "LOOP")) {
			long n;
			if (arc_expr(vm, l->args[0], &n)) return -1;
			if (n <= 0) { pc = l->match; continue; }   /* skip the body and its END */
			if (vm->sp >= ARC_STACK) { fprintf(stderr, "arc: nesting too deep\n"); return -1; }
			vm->stack[vm->sp].kind = ARC_FRAME_LOOP;
			vm->stack[vm->sp].start = pc;
			vm->stack[vm->sp].count = n;
			vm->sp++;
			continue;
		}

		if (!strcmp(l->verb, "IF")) {
			long a, b;
			if (arc_expr(vm, l->args[0], &a) || arc_expr(vm, l->args[2], &b)) return -1;
			int t;
			const char *op = l->args[1];
			if (!strcmp(op, "==")) t = (a == b);
			else if (!strcmp(op, "!=")) t = (a != b);
			else if (!strcmp(op, "<"))  t = (a < b);
			else if (!strcmp(op, ">"))  t = (a > b);
			else if (!strcmp(op, "<=")) t = (a <= b);
			else if (!strcmp(op, ">=")) t = (a >= b);
			else { fprintf(stderr, "arc:%d: bad operator '%s'\n", l->lineno, op); return -1; }

			if (!t && l->alt < 0) { pc = l->match; continue; }  /* no ELSE: past END */
			if (vm->sp >= ARC_STACK) { fprintf(stderr, "arc: nesting too deep\n"); return -1; }
			vm->stack[vm->sp].kind = ARC_FRAME_IF;
			vm->stack[vm->sp].start = pc;
			vm->stack[vm->sp].count = 0;
			vm->sp++;
			if (!t) pc = l->alt;                    /* into the ELSE half */
			continue;
		}

		if (!strcmp(l->verb, "ELSE")) {
			/* Reached by running the IF half: skip the ELSE half. */
			if (vm->sp > 0) vm->sp--;
			pc = l->match;
			continue;
		}

		if (!strcmp(l->verb, "END")) {
			if (vm->sp <= 0) { fprintf(stderr, "arc:%d: END without LOOP/IF\n", l->lineno); return -1; }
			int top = vm->sp - 1;
			if (vm->stack[top].kind == ARC_FRAME_LOOP && --vm->stack[top].count > 0) {
				pc = vm->stack[top].start;          /* round again: the line after LOOP */
				continue;
			}
			vm->sp--;
			continue;
		}

		int rc;
		if      (!strcmp(l->verb, "SET"))     rc = op_set(vm, l, 0);
		else if (!strcmp(l->verb, "ADD"))     rc = op_set(vm, l, 1);
		else if (!strcmp(l->verb, "PRINT"))   rc = op_print(vm, l);
		else if (!strcmp(l->verb, "SLEEP"))   rc = op_sleep(vm, l);
		else if (!strcmp(l->verb, "GPIO"))    rc = op_gpio(vm, l);
		else if (!strcmp(l->verb, "GPIORD"))  rc = op_gpiord(vm, l);
		else if (!strcmp(l->verb, "SENSOR"))  rc = op_sensor(vm, l);
		else if (!strcmp(l->verb, "CANSEND")) rc = op_cansend(vm, l);
		else { fprintf(stderr, "arc:%d: unknown verb '%s'\n", l->lineno, l->verb); return -1; }
		if (rc) {
			fprintf(stderr, "arc:%d: %s failed\n", l->lineno, l->verb);
			return -1;
		}
	}
	return 0;
}
