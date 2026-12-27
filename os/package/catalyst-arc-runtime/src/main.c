/*
 * main.c - the `arc` command: run a Catalyst Arc program package.
 *
 *   arc run   <file.arc>            unpack and execute a package
 *   arc check <file.arc>            unpack and check, but do not run
 *   arc list  <file.arc>            show the package manifest
 *   arc help                        this text
 *
 * A `.arc` package is a gzipped tar. The board ships BusyBox (whose `tar` and
 * `gzip` do the unpacking), so this program only has to read `main.arc` and
 * the `manifest` itself; it does not need libarchive. A bare `main.arc` (not
 * packed) is run as it is, which is handy while writing one.
 *
 * The package is unpacked to a temp dir under /tmp (a tmpfs: nothing touches
 * the card), removed again when the command ends.
 */

#define _GNU_SOURCE
#include "arc.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <limits.h>
#include <sys/wait.h>

static void usage(FILE *out) {
	fprintf(out,
		"Catalyst Arc program runtime\n"
		"  arc run   <file.arc>   unpack and run a package (or a bare main.arc)\n"
		"  arc check <file.arc>   unpack and check it, without running it\n"
		"  arc list  <file.arc>   show the manifest\n"
		"  arc help               this text\n");
}

/* Read a whole file into memory. Returns malloc'd buffer or NULL. */
static char *slurp(const char *path) {
	FILE *f = fopen(path, "rb");
	if (!f) return NULL;
	if (fseek(f, 0, SEEK_END) != 0) { fclose(f); return NULL; }
	long sz = ftell(f);
	if (sz < 0 || fseek(f, 0, SEEK_SET) != 0) { fclose(f); return NULL; }
	char *buf = malloc((size_t)sz + 1);
	if (!buf) { fclose(f); return NULL; }
	size_t got = fread(buf, 1, (size_t)sz, f);
	fclose(f);
	buf[got] = '\0';
	return buf;
}

/* `s` in single quotes for /bin/sh, each ' in it as '\''. */
static int sh_quote(char *out, size_t size, const char *s) {
	size_t n = 0;
	if (n + 1 >= size) return -1;
	out[n++] = '\'';
	for (; *s; s++) {
		if (*s == '\'') {
			if (n + 4 >= size) return -1;
			memcpy(out + n, "'\\''", 4);
			n += 4;
		} else {
			if (n + 1 >= size) return -1;
			out[n++] = *s;
		}
	}
	if (n + 2 > size) return -1;
	out[n++] = '\'';
	out[n] = '\0';
	return 0;
}

static int sh_ok(const char *cmd) {
	int st = system(cmd);
	return st != -1 && WIFEXITED(st) && WEXITSTATUS(st) == 0;
}

static char tmpdir[] = "/tmp/arc.XXXXXX";
static int have_tmp;

static void cleanup(void) {
	if (!have_tmp) return;
	char q[PATH_MAX + 8], cmd[PATH_MAX + 32];
	if (sh_quote(q, sizeof q, tmpdir) == 0) {
		snprintf(cmd, sizeof cmd, "rm -rf %s", q);
		(void)sh_ok(cmd);
	}
	have_tmp = 0;
}

/* Is it gzip (a package), or a bare script? */
static int is_gzip(const char *path) {
	unsigned char m[2] = { 0, 0 };
	FILE *f = fopen(path, "rb");
	if (!f) return -1;
	size_t n = fread(m, 1, 2, f);
	fclose(f);
	return n == 2 && m[0] == 0x1f && m[1] == 0x8b;
}

int main(int argc, char **argv) {
	if (argc < 2) { usage(stderr); return 2; }
	const char *cmd = argv[1];

	if (strcmp(cmd, "help") == 0 || strcmp(cmd, "--help") == 0 || strcmp(cmd, "-h") == 0) {
		usage(stdout);
		return 0;
	}
	if (strcmp(cmd, "run") && strcmp(cmd, "check") && strcmp(cmd, "list")) {
		fprintf(stderr, "arc: no command '%s'\n", cmd);
		usage(stderr);
		return 2;
	}
	if (argc != 3) { usage(stderr); return 2; }
	const char *pkg = argv[2];

	int gz = is_gzip(pkg);
	if (gz < 0) { fprintf(stderr, "arc: cannot read %s\n", pkg); return 1; }

	char script[PATH_MAX], manifest[PATH_MAX];
	if (gz) {
		if (!mkdtemp(tmpdir)) { perror("arc: mkdtemp"); return 1; }
		have_tmp = 1;
		atexit(cleanup);

		char qp[PATH_MAX * 4 + 8], qd[PATH_MAX + 8], line[PATH_MAX * 5 + 64];
		if (sh_quote(qp, sizeof qp, pkg) || sh_quote(qd, sizeof qd, tmpdir)) {
			fprintf(stderr, "arc: path too long\n");
			return 1;
		}
		/* BusyBox tar drops leading / and ../ from member names. */
		snprintf(line, sizeof line, "gzip -dc %s | tar -xf - -C %s 2>/dev/null", qp, qd);
		if (!sh_ok(line)) {
			fprintf(stderr, "arc: not a valid .arc package: %s\n", pkg);
			return 1;
		}
		snprintf(script, sizeof script, "%s/main.arc", tmpdir);
		snprintf(manifest, sizeof manifest, "%s/manifest", tmpdir);
	} else {
		snprintf(script, sizeof script, "%s", pkg);
		manifest[0] = '\0';
	}

	if (strcmp(cmd, "list") == 0) {
		FILE *f = manifest[0] ? fopen(manifest, "r") : NULL;
		if (!f) { fprintf(stderr, "arc: package has no manifest\n"); return 1; }
		char buf[512];
		while (fgets(buf, sizeof buf, f)) fputs(buf, stdout);
		fclose(f);
		return 0;
	}

	char *src = slurp(script);
	if (!src) {
		fprintf(stderr, "arc: package has no main.arc\n");
		return 1;
	}

	struct arc_vm vm;
	arc_vm_init(&vm);
	int bad = arc_load(&vm, src) < 0;
	free(src);
	if (!bad) bad = arc_link(&vm) > 0;
	if (bad) {
		fprintf(stderr, "arc: %s has mistakes; nothing was run\n", pkg);
		arc_vm_free(&vm);
		return 1;
	}

	if (strcmp(cmd, "check") == 0) {
		printf("ok: %d instructions\n", arc_count(&vm));
		arc_vm_free(&vm);
		return 0;
	}

	int rc = arc_run(&vm);
	arc_vm_free(&vm);
	return rc == 0 ? 0 : 1;
}
