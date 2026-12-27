/*
 * stub.c - the board hooks for the host tests: each one prints what it was
 * asked to do, so a test compares the program's output with what it expects.
 *
 * GPIO reads come from the environment (ARC_TEST_<PIN>=0|1), sensors from
 * ARC_TEST_<SENSOR>=<value>; a pin or sensor with no variable fails, as a
 * missing line does on the board.
 */
#include "arc.h"

#include <stdio.h>
#include <stdlib.h>

static int from_env(const char *name, long *value) {
	char var[96];
	snprintf(var, sizeof var, "ARC_TEST_%s", name);
	const char *v = getenv(var);
	if (!v) { fprintf(stderr, "stub: no %s\n", name); return -1; }
	*value = strtol(v, NULL, 10);
	return 0;
}

int arc_gpio_write(const char *pin, int value) {
	printf("[gpio %s=%d]\n", pin, value);
	return 0;
}

int arc_gpio_read(const char *pin, long *value) {
	return from_env(pin, value);
}

int arc_sleep_ms(long ms) {
	printf("[sleep %ld]\n", ms);
	return 0;
}

int arc_sensor_read(const char *sensor, long *value) {
	return from_env(sensor, value);
}

int arc_can_send(uint32_t id, int extended, const uint8_t *data, size_t len) {
	printf(extended ? "[can %08X#" : "[can %03X#", (unsigned)id);
	for (size_t i = 0; i < len; i++) printf("%02X", data[i]);
	printf("]\n");
	return 0;
}
