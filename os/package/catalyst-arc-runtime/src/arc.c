/*
 * arc.c - the Catalyst Arc program-package interpreter.
 *
 * The machine is small and the language is line-oriented. See arc.h for the
 * contract. The verbs, in one table, are:
 *
 *   SET    <reg> <expr>        assign an integer to a register
 *   PRINT  <expr>...           print values and text
 *   SLEEP  <ms>                pause
 *   GPIO   <pin> <0|1>         write a named GPIO line (libgpiod, by name)
 *   GPIORD <pin> <reg>         read a named GPIO line into a register
 *   SENSOR <name> <reg>        read a sensor into a register (IMU, TEMP, VBAT...)
 *   CANSEND <id> <hex...>      send a CAN frame (standard or FD by length)
 *   LABEL  <name>              a jump target
 *   GOTO   <name>              unconditional jump
 *   LOOP   <n>                 begin a loop (n times); END closes it
 *   IF     <a> <op> <b>        begin a conditional; ELSE/END close it
 *   ELSE                       flip the current conditional
 *   END                        close the nearest LOOP / IF
 *   STOP                       end the program
 *
 * An <expr> is a decimal integer or a register name (its value). A string in
 * double quotes is taken literally for PRINT.
 */

#include "arc.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>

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
	if (arc_is_num(s)) { *out = strtol(s, NULL, 10); return 0; }
	*out = arc_reg_get(vm, s, &found);
	if (found) return 0;
	fprintf(stderr, "arc: unknown value '%s'\n", s);
	return -1;
}

/* Decode one raw line into a verb + arguments. */
int arc_decode(const char *raw, int lineno, struct arc_line *out) {
	char buf[ARC_LINE_MAX];
	size_t n = 0;
	const char *p = raw;
	int in_arg = 0, in_str = 0;
	int started = 0;

	memset(out, 0, sizeof *out);

	while (*p && n < sizeof buf - 1) {
		char c = *p++;
		if (!started) {
			if (isspace((unsigned char)c)) continue;
			if (c == '#') return 0;              /* whole line is a comment */
			started = 1;
		}
		if (c == '#') break;                      /* trailing comment */
		if (c == '"') { in_str = !in_str; continue; }
		if (!in_str && isspace((unsigned char)c)) {
			if (in_arg) { buf[n++] = '\0'; in_arg = 0; }
			continue;
		}
		buf[n++] = c;
		in_arg = 1;
	}
	if (in_arg) buf[n++] = '\0';
	buf[n] = '\0';

	if (!started) return 0;

	char *tok = buf;
	int tok_idx = 0;
	while (*tok && out->nargs < ARC_ARGS_MAX) {
		if (tok_idx == 0) {
			for (char *q = tok; *q; q++) *q = (char)toupper((unsigned char)*q);
			strncpy(out->verb, tok, sizeof out->verb - 1);
		} else {
			strncpy(out->args[tok_idx - 1], tok, ARC_NAME_MAX - 1);
			out->nargs++;
		}
		tok_idx++;
		tok += strlen(tok) + 1;
	}
	out->lineno = lineno;
	return 0;
}

int arc_vm_init(struct arc_vm *vm) {
	memset(vm, 0, sizeof *vm);
	vm->max_steps = 1000000;
	return 0;
}

void arc_vm_free(struct arc_vm *vm) {
	if (vm->lines) free(vm->lines);
	memset(vm, 0, sizeof *vm);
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
	if (vm->nregs >= ARC_REGS) { fprintf(stderr, "arc: out of registers\n"); return -1; }
	struct arc_reg *r = &vm->regs[vm->nregs++];
	strncpy(r->name, name, sizeof r->name - 1);
	r->value = value;
	r->used = 1;
	return 0;
}

static int arc_find_label(struct arc_vm *vm, const char *name) {
	for (int i = 0; i < vm->nlines; i++)
		if (strcmp(vm->lines[i].verb, "LABEL") == 0 && vm->lines[i].nargs >= 1 &&
		    strcmp(vm->lines[i].args[0], name) == 0)
			return i;
	return -1;
}

/* Does the verb open a block? */
static int arc_opens(const char *v) {
	return strcmp(v, "LOOP") == 0 || strcmp(v, "IF") == 0;
}

/* --- the data verbs ------------------------------------------------------ */

static int op_set(struct arc_vm *vm, struct arc_line *l) {
	long v;
	if (l->nargs != 2) { fprintf(stderr, "arc:%d: SET needs <reg> <expr>\n", l->lineno); return -1; }
	if (arc_expr(vm, l->args[1], &v)) return -1;
	return arc_reg_set(vm, l->args[0], v);
}

static int op_print(struct arc_vm *vm, struct arc_line *l) {
	if (vm->quiet) return 0;
	for (int i = 0; i < l->nargs; i++) {
		if (i) putchar(' ');
		int found; long v;
		v = arc_reg_get(vm, l->args[i], &found);
		if (found) printf("%ld", v);
		else printf("%s", l->args[i]);
	}
	putchar('\n');
	return 0;
}

static int op_sleep(struct arc_vm *vm, struct arc_line *l) {
	long ms;
	if (l->nargs != 1 || arc_expr(vm, l->args[0], &ms)) {
		fprintf(stderr, "arc:%d: SLEEP needs <ms>\n", l->lineno); return -1;
	}
	return arc_sleep_ms(ms);
}

static int op_gpio(struct arc_vm *vm, struct arc_line *l) {
	long v;
	if (l->nargs != 2 || arc_expr(vm, l->args[1], &v)) {
		fprintf(stderr, "arc:%d: GPIO needs <pin> <0|1>\n", l->lineno); return -1;
	}
	return arc_gpio_write(l->args[0], v != 0);
}

static int op_gpiord(struct arc_vm *vm, struct arc_line *l) {
	long v;
	if (l->nargs != 2) { fprintf(stderr, "arc:%d: GPIORD needs <pin> <reg>\n", l->lineno); return -1; }
	if (arc_gpio_read(l->args[0], &v)) return -1;
	return arc_reg_set(vm, l->args[1], v);
}

static int op_sensor(struct arc_vm *vm, struct arc_line *l) {
	long v;
	if (l->nargs != 2) { fprintf(stderr, "arc:%d: SENSOR needs <name> <reg>\n", l->lineno); return -1; }
	if (arc_sensor_read(l->args[0], &v)) return -1;
	return arc_reg_set(vm, l->args[1], v);
}

static int op_cansend(struct arc_vm *vm, struct arc_line *l) {
	long id;
	uint8_t data[64];
	size_t len = 0;
	if (l->nargs < 2 || arc_expr(vm, l->args[0], &id)) {
		fprintf(stderr, "arc:%d: CANSEND needs <id> <hex byte>...\n", l->lineno); return -1;
	}
	for (int i = 1; i < l->nargs && len < 64; i++)
		data[len++] = (uint8_t)strtoul(l->args[i], NULL, 16);
	return arc_can_send(id, len > 8, data, len);
}

/* --- the main loop -------------------------------------------------------- */

int arc_run(struct arc_vm *vm) {
	vm->steps = 0;
	for (int pc = 0; pc < vm->nlines; pc++) {
		struct arc_line *l = &vm->lines[pc];
		if (!l->verb[0]) continue;               /* blank / comment */

		if (vm->steps++ > vm->max_steps) { fprintf(stderr, "arc: step limit hit\n"); return -1; }

		if (!strcmp(l->verb, "LABEL")) continue;
		if (!strcmp(l->verb, "STOP")) return 0;

		if (!strcmp(l->verb, "GOTO")) {
			int t = arc_find_label(vm, l->args[0]);
			if (t < 0) { fprintf(stderr, "arc:%d: no label '%s'\n", l->lineno, l->args[0]); return -1; }
			pc = t;
			continue;
		}

		if (!strcmp(l->verb, "LOOP")) {
			long n;
			if (l->nargs != 1 || arc_expr(vm, l->args[0], &n)) {
				fprintf(stderr, "arc:%d: LOOP needs <count>\n", l->lineno); return -1;
			}
			if (vm->sp >= ARC_STACK) { fprintf(stderr, "arc: nesting too deep\n"); return -1; }
			if (n <= 0) {                          /* skip the body */
				int d = 1;
				while (++pc < vm->nlines && d > 0) {
					if (arc_opens(vm->lines[pc].verb)) d++;
					else if (!strcmp(vm->lines[pc].verb, "END")) d--;
				}
				pc--;
				continue;
			}
			vm->stack[vm->sp].ret = pc;             /* jump back to LOOP itself */
			vm->stack[vm->sp].count = n;
			vm->sp++;
			continue;
		}

		if (!strcmp(l->verb, "IF")) {
			long a, b;
			if (l->nargs != 3 || arc_expr(vm, l->args[0], &a) || arc_expr(vm, l->args[2], &b)) {
				fprintf(stderr, "arc:%d: IF needs <a> <op> <b>\n", l->lineno); return -1;
			}
			int t = 0;
			if (!strcmp(l->args[1], "==")) t = (a == b);
			else if (!strcmp(l->args[1], "!=")) t = (a != b);
			else if (!strcmp(l->args[1], "<"))  t = (a < b);
			else if (!strcmp(l->args[1], ">"))  t = (a > b);
			else if (!strcmp(l->args[1], "<=")) t = (a <= b);
			else if (!strcmp(l->args[1], ">=")) t = (a >= b);
			else { fprintf(stderr, "arc:%d: bad operator '%s'\n", l->lineno, l->args[1]); return -1; }

			if (vm->sp >= ARC_STACK) { fprintf(stderr, "arc: nesting too deep\n"); return -1; }
			vm->stack[vm->sp].ret = 0;              /* 0 marks an IF (not LOOP) */
			vm->stack[vm->sp].count = t;            /* 1 = take the branch */
			vm->sp++;
			if (!t) {                               /* skip to ELSE or END */
				int d = 1;
				while (++pc < vm->nlines && d > 0) {
					const char *v2 = vm->lines[pc].verb;
					if (arc_opens(v2)) d++;
					else if (!strcmp(v2, "END")) d--;
					else if (!strcmp(v2, "ELSE") && d == 1) d = 0;
				}
				pc--;
			}
			continue;
		}

		if (!strcmp(l->verb, "ELSE")) {
			if (vm->sp > 0 && vm->stack[vm->sp - 1].ret == 0)
				vm->stack[vm->sp - 1].count = !vm->stack[vm->sp - 1].count;
			continue;
		}

		if (!strcmp(l->verb, "END")) {
			if (vm->sp <= 0) { fprintf(stderr, "arc:%d: END without LOOP/IF\n", l->lineno); return -1; }
			vm->sp--;
			if (vm->stack[vm->sp].ret == 0) continue;   /* closing an IF */
			if (--vm->stack[vm->sp].count > 0) pc = vm->stack[vm->sp].ret;  /* loop again */
			continue;
		}

		/* Data verbs. */
		int rc = -1;
		if      (!strcmp(l->verb, "SET"))     rc = op_set(vm, l);
		else if (!strcmp(l->verb, "PRINT"))   rc = op_print(vm, l);
		else if (!strcmp(l->verb, "SLEEP"))   rc = op_sleep(vm, l);
		else if (!strcmp(l->verb, "GPIO"))    rc = op_gpio(vm, l);
		else if (!strcmp(l->verb, "GPIORD"))  rc = op_gpiord(vm, l);
		else if (!strcmp(l->verb, "SENSOR"))  rc = op_sensor(vm, l);
		else if (!strcmp(l->verb, "CANSEND")) rc = op_cansend(vm, l);
		else { fprintf(stderr, "arc:%d: unknown verb '%s'\n", l->lineno, l->verb); return -1; }
		if (rc) return -1;
	}
	return 0;
}
