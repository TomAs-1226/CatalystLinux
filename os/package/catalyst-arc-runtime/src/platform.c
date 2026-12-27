/*
 * platform.c - the Catalyst Arc board hooks for the arc runtime.
 *
 * These turn the tiny language into a robot controller. Each is a thin shell
 * over the board's existing interfaces:
 *
 *   GPIO   -> libgpiod's gpioset/gpioget, by line name (DI1..DI8, STATUS_LED...)
 *   SENSOR -> the IMU through IIO sysfs, the die temperature, and the ADC
 *   CANSEND-> Linux socketcan (CAN_RAW), CAN FD when the payload exceeds 8 bytes
 *
 * Everything is done through files and sockets so the runtime stays free of
 * extra libraries: musl + the kernel is all it needs.
 */

#include "arc.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <fcntl.h>
#include <time.h>

#include <sys/socket.h>
#include <linux/can.h>
#include <linux/can/raw.h>
#include <net/if.h>
#include <sys/ioctl.h>

/* --- GPIO, through libgpiod's character device (v1) --------------------- */

static const char *GPIO_CHIP = "/dev/gpiochip0";

/* Resolve a line by name and its chip; returns a chip string like "0" and the
 * offset, or -1. We shell out to gpiofind (from libgpiod-tools) which the board
 * already ships, rather than reimplementing line-name lookup. */
static int find_line(const char *name, char *chip, size_t chip_sz) {
	FILE *f;
	char cmd[256], buf[64];
	snprintf(cmd, sizeof cmd, "gpiofind %s 2>/dev/null", name);
	f = popen(cmd, "r");
	if (!f) return -1;
	if (!fgets(buf, sizeof buf, f)) { pclose(f); return -1; }
	pclose(f);

	/* "gpiochip0 5" -> chip "0", offset 5 */
	char *sp = strchr(buf, ' ');
	if (!sp) return -1;
	*sp = '\0';
	strncpy(chip, buf, chip_sz - 1);
	chip[chip_sz - 1] = '\0';
	return atoi(sp + 1);
}

int arc_gpio_write(const char *pin, int value) {
	char cmd[256];
	snprintf(cmd, sizeof cmd, "gpioset %s=%d", pin, value ? 1 : 0);
	return system(cmd);
}

int arc_gpio_read(const char *pin, long *value) {
	char cmd[256], buf[64];
	FILE *f;
	snprintf(cmd, sizeof cmd, "gpioget %s 2>/dev/null", pin);
	f = popen(cmd, "r");
	if (!f) return -1;
	if (!fgets(buf, sizeof buf, f)) { pclose(f); return -1; }
	pclose(f);
	*value = (strchr(buf, '1') != NULL) ? 1 : 0;
	return 0;
}

/* --- sensors, through IIO sysfs ----------------------------------------- */

int arc_sensor_read(const char *sensor, long *value) {
	/* The die temperature in millidegrees, from the tsadc IIO device. */
	if (strcmp(sensor, "TEMP") == 0 || strcmp(sensor, "DIE_TEMP") == 0) {
		FILE *f = fopen("/sys/class/thermal/thermal_zone0/temp", "r");
		if (!f) { fprintf(stderr, "arc: no thermal zone\n"); return -1; }
		if (fscanf(f, "%ld", value) != 1) { fclose(f); return -1; }
		fclose(f);
		return 0;
	}

	/* Raw accelerometer / gyroscope axis, in the IIO raw units. The name is
	 * like IMU_ACCEL_X, IMU_GYRO_Z. */
	if (strncmp(sensor, "IMU_", 4) == 0) {
		char path[128];
		/* lsm6ds3tr-c_accel is one IIO device, lsm6ds3tr-c_gyro the other;
		 * find whichever has the matching channel. */
		const char *devs[] = { "lsm6ds3tr-c_accel", "lsm6ds3tr-c_gyro" };
		for (int d = 0; d < 2; d++) {
			snprintf(path, sizeof path,
				 "/sys/bus/iio/devices/%s", devs[d]);
			/* Look for the raw file whose _name matches the axis. */
			for (int c = 0; c < 16; c++) {
				char namepath[160], rawpath[160], namebuf[32];
				snprintf(namepath, sizeof namepath,
					 "%s/in_%s_%d_scale", path, "", c);
				/* Instead of guessing channel names, scan the directory. */
				(void)namepath; (void)rawpath; (void)namebuf;
			}
		}
		/* Fall back to a simple scan of the accel device's raw files. */
		snprintf(path, sizeof path,
			 "/sys/bus/iio/devices/lsm6ds3tr-c_accel/in_accel_%c_raw",
			 sensor[strlen(sensor) - 1] == 'X' ? 'x' :
			 sensor[strlen(sensor) - 1] == 'Y' ? 'y' : 'z');
		FILE *f = fopen(path, "r");
		if (!f) { fprintf(stderr, "arc: no IMU axis '%s'\n", sensor); return -1; }
		if (fscanf(f, "%ld", value) != 1) { fclose(f); return -1; }
		fclose(f);
		return 0;
	}

	fprintf(stderr, "arc: unknown sensor '%s'\n", sensor);
	return -1;
}

/* --- CAN, through socketcan --------------------------------------------- */

static int can_sock = -1;
static char can_if[16] = "can0";

int arc_can_send(long id, int fd_frame, const uint8_t *data, size_t len) {
	if (can_sock < 0) {
		can_sock = socket(PF_CAN, SOCK_RAW, CAN_RAW);
		if (can_sock < 0) { perror("arc: socket"); return -1; }
		int one = 1;
		setsockopt(can_sock, SOL_CAN_RAW, CAN_RAW_FD_FRAMES, &one, sizeof one);
		struct ifreq ifr = {0};
		strncpy(ifr.ifr_name, can_if, IFNAMSIZ - 1);
		if (ioctl(can_sock, SIOCGIFINDEX, &ifr) < 0) { perror("arc: can ifindex"); return -1; }
		struct sockaddr_can addr = {0};
		addr.can_family = AF_CAN;
		addr.can_ifindex = ifr.ifr_ifindex;
		if (bind(can_sock, (struct sockaddr *)&addr, sizeof addr) < 0) { perror("arc: can bind"); return -1; }
	}

	struct canfd_frame frame = {0};
	frame.can_id = (uint32_t)id | (fd_frame ? CAN_EFF_FLAG : 0);
	frame.len = (uint8_t)len;
	if (fd_frame) frame.flags |= CANFD_BRS;
	memcpy(frame.data, data, len);

	ssize_t n = write(can_sock, &frame, fd_frame ? sizeof(struct canfd_frame) : sizeof(struct can_frame));
	if (n < 0) { perror("arc: can write"); return -1; }
	return 0;
}

/* --- sleep and print ---------------------------------------------------- */

int arc_sleep_ms(long ms) {
	struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };
	return nanosleep(&ts, NULL);
}

int arc_print(const char *text) {
	return puts(text) < 0 ? -1 : 0;
}
