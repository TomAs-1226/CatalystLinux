/*
 * main.c - the `arc` command: run a Catalyst Arc program package.
 *
 *   arc run   <file.arc>            unpack and execute a package
 *   arc check <file.arc>            unpack and decode, but do not run
 *   arc list  <file.arc>            show the package manifest
 *   arc help                        this text
 *
 * A `.arc` package is a gzipped tar. The board ships BusyBox (whose `tar` and
 * `gzip` do the unpacking), so this program only has to decompress and read
 * `main.arc` plus the `manifest` itself; it does not need libarchive.
 *
 * The package is unpacked to a temp dir under /tmp, `main.arc` is decoded line
 * by line, and the interpreter runs. On a read-only root, /tmp is a tmpfs, so
 * nothing touches the card.
 */

#include "arc.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <limits.h>

static void usage(FILE *out) {
	fprintf(out,
		"Catalyst Arc program runtime\n"
		"  arc run   <file.arc>   unpack and run a package\n"
		"  arc check <file.arc>   unpack and decode (no execution)\n"
		"  arc list  <file.arc>   show the manifest\n"
		"  arc help               this text\n");
}

/* Read a whole file into memory. Returns malloc'd buffer or NULL. */
static char *slurp(const char *path, size_t *len) {
	FILE *f = fopen(path, "rb");
	if (!f) return NULL;
	fseek(f, 0, SEEK_END);
	long sz = ftell(f);
	fseek(f, 0, SEEK_SET);
	if (sz < 0) { fclose(f); return NULL; }
	char *buf = malloc((size_t)sz + 1);
	if (!buf) { fclose(f); return NULL; }
	size_t got = fread(buf, 1, (size_t)sz, f);
	fclose(f);
	buf[got] = '\0';
	*len = got;
	return buf;
}

/* Split a buffer into lines, decode each, store in the vm. */
static int load_script(struct arc_vm *vm, const char *src) {
	/* Count lines first. */
	int count = 1;
	for (const char *p = src; *p; p++) if (*p == '\n') count++;

	vm->lines = calloc((size_t)count, sizeof(struct arc_line));
	if (!vm->lines) { fprintf(stderr, "arc: out of memory\n"); return -1; }

	const char *start = src;
	int i = 0;
	while (*start) {
		const char *end = strchr(start, '\n');
		size_t n = end ? (size_t)(end - start) : strlen(start);
		char line[ARC_LINE_MAX];
		if (n >= sizeof line) n = sizeof line - 1;
		memcpy(line, start, n);
		line[n] = '\0';
		if (arc_decode(line, i + 1, &vm->lines[i]) < 0) return -1;
		vm->nlines = ++i;
		if (!end) break;
		start = end + 1;
	}
	return 0;
}

int main(int argc, char **argv) {
	if (argc < 2) { usage(stderr); return 2; }
	const char *cmd = argv[1];

	if (strcmp(cmd, "help") == 0) { usage(stdout); return 0; }
	if (argc < 3) { usage(stderr); return 2; }
	const char *pkg = argv[2];

	/* Unpack to a fresh temp dir. */
	char tmp[] = "/tmp/arc.XXXXXX";
	char *dir = mkdtemp(tmp);
	if (!dir) { perror("arc: mkdtemp"); return 1; }

	char cmdline[PATH_MAX];
	snprintf(cmdline, sizeof cmdline,
		 "gzip -dc %s | tar -xf - -C %s 2>/dev/null", pkg, dir);
	if (system(cmdline) != 0) {
		fprintf(stderr, "arc: not a valid .arc package: %s\n", pkg);
		return 1;
	}

	/* Show the manifest. */
	if (strcmp(cmd, "list") == 0) {
		char mpath[PATH_MAX];
		snprintf(mpath, sizeof mpath, "%s/manifest", dir);
		FILE *f = fopen(mpath, "r");
		if (f) {
			char buf[512];
			while (fgets(buf, sizeof buf, f)) fputs(buf, stdout);
			fclose(f);
		} else {
			fprintf(stderr, "arc: package has no manifest\n");
		}
		return 0;
	}

	char mpath[PATH_MAX];
	snprintf(mpath, sizeof mpath, "%s/main.arc", dir);
	size_t len;
	char *src = slurp(mpath, &len);
	if (!src) {
		fprintf(stderr, "arc: package has no main.arc\n");
		return 1;
	}

	struct arc_vm vm;
	arc_vm_init(&vm);
	if (load_script(&vm, src) < 0) { arc_vm_free(&vm); free(src); return 1; }
	free(src);

	if (strcmp(cmd, "check") == 0) {
		printf("ok: %d instructions, %d registers\n", vm.nlines, vm.nregs);
		arc_vm_free(&vm);
		return 0;
	}

	int rc = arc_run(&vm);
	arc_vm_free(&vm);
	return rc == 0 ? 0 : 1;
}
