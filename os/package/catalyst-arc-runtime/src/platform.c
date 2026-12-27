/*
 * platform.c - the Catalyst Arc board hooks for the arc runtime.
 *
 * These turn the tiny language into a robot controller. Each is a thin shell
 * over the board's existing interfaces:
 *
 *   GPIO   -> libgpiod 1.x's gpiofind/gpioset/gpioget, by line name (DI1..DI8,
 *             FLOW_INT...); STATUS_LED is the LED driver's red:status
 *   SENSOR -> the die temperature (thermal zone), the IMU and the SARADC
 *             through IIO sysfs
 *   CANSEND-> Linux socketcan (CAN_RAW) on can0; CAN FD when over 8 bytes
 *
 * Everything is done through files and sockets so the runtime stays free of
 * extra libraries: musl + the kernel is all it needs.
 */

#define _GNU_SOURCE
#include "arc.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <errno.h>
#include <unistd.h>
#include <dirent.h>
#include <time.h>
#include <sys/wait.h>

#include <sys/socket.h>
#include <sys/ioctl.h>
#include <net/if.h>
#include <linux/can.h>
#include <linux/can/raw.h>

/* --- GPIO, through libgpiod 1.x's tools --------------------------------- */

/* A line name is letters, digits and _ only: it goes into a shell command. */
static int name_ok(const char *s) {
	if (!*s) return 0;
	for (; *s; s++)
		if (!isalnum((unsigned char)*s) && *s != '_' && *s != '-') return 0;
	return 1;
}

/* "DI1" -> "gpiochip0", 21, through gpiofind. -1 if there is no such line. */
static int find_line(const char *name, char *chip, size_t chip_sz) {
	char cmd[96], buf[48];
	if (!name_ok(name)) { fprintf(stderr, "arc: '%s' is not a line name\n", name); return -1; }
	snprintf(cmd, sizeof cmd, "gpiofind %s 2>/dev/null", name);
	FILE *f = popen(cmd, "r");
	if (!f) return -1;
	char *got = fgets(buf, sizeof buf, f);
	pclose(f);
	char *sp = got ? strchr(buf, ' ') : NULL;
	if (!sp) { fprintf(stderr, "arc: no GPIO line named '%s' (see gpioinfo)\n", name); return -1; }
	*sp = '\0';
	snprintf(chip, chip_sz, "%s", buf);
	return atoi(sp + 1);
}

/* The status LED belongs to the LED driver, not to gpioset: write it there,
 * after taking it off its heartbeat. */
#define STATUS_LED_DIR "/sys/class/leds/red:status"

static int write_file(const char *path, const char *text) {
	FILE *f = fopen(path, "w");
	if (!f) return -1;
	int bad = fputs(text, f) < 0;
	return (fclose(f) != 0 || bad) ? -1 : 0;
}

int arc_gpio_write(const char *pin, int value) {
	if (!strcmp(pin, "STATUS_LED")) {
		if (write_file(STATUS_LED_DIR "/trigger", "none") ||
		    write_file(STATUS_LED_DIR "/brightness", value ? "1" : "0")) {
			fprintf(stderr, "arc: cannot set the status LED\n");
			return -1;
		}
		return 0;
	}
	char chip[64], cmd[128];
	int off = find_line(pin, chip, sizeof chip);
	if (off < 0) return -1;
	snprintf(cmd, sizeof cmd, "gpioset %s %d=%d", chip, off, value ? 1 : 0);
	int st = system(cmd);
	if (st == -1 || !WIFEXITED(st) || WEXITSTATUS(st) != 0) {
		fprintf(stderr, "arc: gpioset %s failed (is the line an input, or in use?)\n", pin);
		return -1;
	}
	return 0;
}

int arc_gpio_read(const char *pin, long *value) {
	char chip[64], cmd[128], buf[32];
	int off = find_line(pin, chip, sizeof chip);
	if (off < 0) return -1;
	snprintf(cmd, sizeof cmd, "gpioget %s %d 2>/dev/null", chip, off);
	FILE *f = popen(cmd, "r");
	if (!f) return -1;
	char *got = fgets(buf, sizeof buf, f);
	int st = pclose(f);
	if (!got || st == -1 || !WIFEXITED(st) || WEXITSTATUS(st) != 0 ||
	    (buf[0] != '0' && buf[0] != '1')) {
		fprintf(stderr, "arc: gpioget %s failed\n", pin);
		return -1;
	}
	*value = buf[0] == '1';
	return 0;
}

/* --- sensors ------------------------------------------------------------- */

static int read_long(const char *path, long *v) {
	FILE *f = fopen(path, "r");
	if (!f) return -1;
	int ok = fscanf(f, "%ld", v) == 1;
	fclose(f);
	return ok ? 0 : -1;
}

static int read_double(const char *path, double *v) {
	FILE *f = fopen(path, "r");
	if (!f) return -1;
	int ok = fscanf(f, "%lf", v) == 1;
	fclose(f);
	return ok ? 0 : -1;
}

/* The IIO device whose name ends in `suffix` (st_lsm6dsx names its two
 * "lsm6ds3tr-c_accel" and "lsm6ds3tr-c_gyro"), or, with a NULL suffix, the
 * first that has the file `has` (the SARADC: in_voltage_scale). */
static int iio_find(const char *suffix, const char *has, char *dir, size_t dir_sz) {
	DIR *d = opendir("/sys/bus/iio/devices");
	if (!d) return -1;
	struct dirent *e;
	int found = -1;
	while (found && (e = readdir(d))) {
		if (strncmp(e->d_name, "iio:device", 10)) continue;
		char path[300], name[64];
		if (has) {
			snprintf(path, sizeof path, "/sys/bus/iio/devices/%s/%s", e->d_name, has);
			if (access(path, R_OK) == 0) found = 0;
		} else {
			snprintf(path, sizeof path, "/sys/bus/iio/devices/%s/name", e->d_name);
			FILE *f = fopen(path, "r");
			if (!f) continue;
			char *got = fgets(name, sizeof name, f);
			fclose(f);
			if (!got) continue;
			name[strcspn(name, "\n")] = '\0';
			size_t n = strlen(name), s = strlen(suffix);
			if (n >= s && !strcmp(name + n - s, suffix)) found = 0;
		}
		if (!found) snprintf(dir, dir_sz, "/sys/bus/iio/devices/%s", e->d_name);
	}
	closedir(d);
	return found;
}

/* A SARADC input in millivolts at the pin, times the board's divider. */
static int adc_mv(int channel, double divider, long *value) {
	char dir[300], path[340];
	long raw;
	double scale;
	if (iio_find(NULL, "in_voltage_scale", dir, sizeof dir)) { fprintf(stderr, "arc: no SARADC\n"); return -1; }
	snprintf(path, sizeof path, "%s/in_voltage%d_raw", dir, channel);
	if (read_long(path, &raw)) return -1;
	snprintf(path, sizeof path, "%s/in_voltage_scale", dir);
	if (read_double(path, &scale)) return -1;
	*value = (long)(raw * scale * divider + 0.5);
	return 0;
}

int arc_sensor_read(const char *sensor, long *value) {
	/* The die temperature in millidegrees. */
	if (!strcmp(sensor, "TEMP") || !strcmp(sensor, "DIE_TEMP")) {
		if (read_long("/sys/class/thermal/thermal_zone0/temp", value)) {
			fprintf(stderr, "arc: no thermal zone\n");
			return -1;
		}
		return 0;
	}

	/* The board's supply and the analog input, in millivolts: VBAT is IN2
	 * through 100k/10k (x11), AIN is IN3 through 47k/10k (x5.7). */
	if (!strcmp(sensor, "VBAT")) return adc_mv(2, 11.0, value);
	if (!strcmp(sensor, "AIN")) return adc_mv(3, 5.7, value);

	/* One raw IMU axis, in the IIO device's raw units:
	 * IMU_ACCEL_X/Y/Z and IMU_GYRO_X/Y/Z. */
	if (!strncmp(sensor, "IMU_", 4)) {
		const char *kind = sensor + 4;
		const char *suffix, *chan;
		if (!strncmp(kind, "ACCEL_", 6)) { suffix = "_accel"; chan = "accel"; kind += 6; }
		else if (!strncmp(kind, "GYRO_", 5)) { suffix = "_gyro"; chan = "anglvel"; kind += 5; }
		else kind = "";
		if (strlen(kind) != 1 || !strchr("XYZ", kind[0])) {
			fprintf(stderr, "arc: no IMU axis '%s' (IMU_ACCEL_X..Z, IMU_GYRO_X..Z)\n", sensor);
			return -1;
		}
		char dir[300], path[340];
		if (iio_find(suffix, NULL, dir, sizeof dir)) { fprintf(stderr, "arc: the IMU is not there\n"); return -1; }
		snprintf(path, sizeof path, "%s/in_%s_%c_raw", dir, chan, tolower((unsigned char)kind[0]));
		if (read_long(path, value)) { fprintf(stderr, "arc: cannot read %s\n", path); return -1; }
		return 0;
	}

	fprintf(stderr, "arc: unknown sensor '%s' (TEMP, VBAT, AIN, IMU_ACCEL_X..Z, IMU_GYRO_X..Z)\n", sensor);
	return -1;
}

/* --- CAN, through socketcan --------------------------------------------- */

static int can_sock = -1;
static const char *can_if = "can0";

int arc_can_send(uint32_t id, int extended, const uint8_t *data, size_t len) {
	if (can_sock < 0) {
		int s = socket(PF_CAN, SOCK_RAW, CAN_RAW);
		if (s < 0) { perror("arc: CAN socket"); return -1; }
		int one = 1;
		/* Only matters for frames over 8 bytes; a classic-only bus refuses it. */
		(void)setsockopt(s, SOL_CAN_RAW, CAN_RAW_FD_FRAMES, &one, sizeof one);
		struct ifreq ifr;
		memset(&ifr, 0, sizeof ifr);
		snprintf(ifr.ifr_name, sizeof ifr.ifr_name, "%s", can_if);
		if (ioctl(s, SIOCGIFINDEX, &ifr) < 0) { perror("arc: no can0"); close(s); return -1; }
		struct sockaddr_can addr;
		memset(&addr, 0, sizeof addr);
		addr.can_family = AF_CAN;
		addr.can_ifindex = ifr.ifr_ifindex;
		if (bind(s, (struct sockaddr *)&addr, sizeof addr) < 0) { perror("arc: CAN bind"); close(s); return -1; }
		can_sock = s;
	}

	struct canfd_frame frame;
	memset(&frame, 0, sizeof frame);
	frame.can_id = extended ? (id & CAN_EFF_MASK) | CAN_EFF_FLAG : (id & CAN_SFF_MASK);
	frame.len = (uint8_t)len;
	memcpy(frame.data, data, len);
	size_t size = sizeof(struct can_frame);
	if (len > 8) {
		frame.flags = CANFD_BRS;
		size = sizeof(struct canfd_frame);
	}
	ssize_t n = write(can_sock, &frame, size);
	if (n != (ssize_t)size) {
		if (n < 0 && errno == EINVAL && len > 8)
			fprintf(stderr, "arc: can0 is not in FD mode: frames over 8 bytes need it\n");
		else
			perror("arc: CAN write");
		return -1;
	}
	return 0;
}

/* --- sleep --------------------------------------------------------------- */

int arc_sleep_ms(long ms) {
	struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };
	while (nanosleep(&ts, &ts) < 0) {
		if (errno != EINTR) { perror("arc: sleep"); return -1; }
	}
	return 0;
}
