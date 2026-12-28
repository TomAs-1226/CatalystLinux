// SPDX-License-Identifier: MIT
/*
 * m0ctl: talk to the Catalyst Arc's M0 firmware from Linux, for bring-up and
 * tests. Uses the same frame codec as the firmware (app/proto.c).
 *
 *   m0ctl [-d /dev/rpmsgN] ping            one PING, prints the TELEMETRY answer
 *   m0ctl [-d ...] sync [rounds]           TIME_SYNC rounds: round trip and offset
 *   m0ctl [-d ...] watch [-e mask] [-m mode] [-t seconds]
 *                                          CONFIG + START_ACQ, print every frame,
 *                                          check CRC and seq gaps, STOP at the end
 *
 * The device is the rpmsg_char node for the M0's "rpmsg-raw" endpoint; by
 * default the first /dev/rpmsgN whose sysfs name is rpmsg-raw. One read() is
 * one frame, one write() sends one frame.
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include "proto.h"

static int fd = -1;
static uint16_t tx_seq;
static int have_rx_seq;
static uint16_t next_rx_seq;
static unsigned long gaps, bad;

static uint64_t now_ns(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

static const char *find_dev(void)
{
	static char path[300];
	DIR *d = opendir("/sys/class/rpmsg");
	struct dirent *e;

	if (!d)
		return "/dev/rpmsg0";
	while ((e = readdir(d))) {
		char p[300], name[64] = "";
		FILE *f;

		if (strncmp(e->d_name, "rpmsg", 5) || !strncmp(e->d_name, "rpmsg_ctrl", 10))
			continue;
		snprintf(p, sizeof p, "/sys/class/rpmsg/%s/name", e->d_name);
		f = fopen(p, "r");
		if (!f)
			continue;
		if (fgets(name, sizeof name, f) && !strncmp(name, "rpmsg-raw", 9)) {
			snprintf(path, sizeof path, "/dev/%s", e->d_name);
			fclose(f);
			closedir(d);
			return path;
		}
		fclose(f);
	}
	closedir(d);
	return "/dev/rpmsg0";
}

static int send_frame(uint8_t type, const uint8_t *p, uint16_t len)
{
	uint8_t f[M0P_MAX_FRAME];
	size_t n = m0p_encode(f, sizeof f, type, tx_seq, p, len);

	if (!n || write(fd, f, n) != (ssize_t)n) {
		perror("m0ctl: write");
		return -1;
	}
	return tx_seq++;
}

/* Wait up to ms for one good frame; returns its length (payload copied). */
static int recv_frame(int ms, struct m0p_frame *fr, uint8_t *buf)
{
	struct pollfd pfd = { .fd = fd, .events = POLLIN };
	ssize_t n;
	int rc;

	if (poll(&pfd, 1, ms) <= 0)
		return 0;
	n = read(fd, buf, M0P_MAX_FRAME + 16);
	if (n <= 0)
		return -1;
	rc = m0p_decode(buf, (size_t)n, fr);
	if (rc != M0P_OK) {
		bad++;
		fprintf(stderr, "bad frame (%d bytes): error %d\n", (int)n, rc);
		return 0;
	}
	if (have_rx_seq && fr->seq != next_rx_seq) {
		gaps++;
		fprintf(stderr, "seq gap: expected %u, got %u\n", next_rx_seq, fr->seq);
	}
	have_rx_seq = 1;
	next_rx_seq = (uint16_t)(fr->seq + 1);
	return (int)n;
}

static void print_frame(const struct m0p_frame *fr)
{
	switch (fr->type) {
	case M0P_TELEMETRY: {
		struct m0p_telemetry t;

		m0p_unpack_telemetry(fr->payload, &t);
		printf("TELEMETRY  t=%u us state=%u imu_hz=%u enc_hz=%u load=%u%% dropped=%u overrun=%u temp=%s\n",
		       t.t_m0_us, t.state, t.imu_hz, t.enc_hz, t.cpu_load_pct, t.dropped, t.overrun,
		       t.temp_m0_c == -32768 ? "n/a" : "measured");
		break;
	}
	case M0P_ENCODER_TICK: {
		struct m0p_encoder_tick e;

		m0p_unpack_encoder_tick(fr->payload, &e);
		printf("ENCODER    t=%u us id=%u dir=%s delta=%d pos=%d period=%u us\n", e.t_m0_us,
		       e.encoder_id, e.flags & 1 ? "fwd" : "rev", e.delta, e.position, e.period_us);
		break;
	}
	case M0P_ACK_M0: {
		struct m0p_ack a;

		m0p_unpack_ack(fr->payload, &a);
		printf("ACK_M0     type=0x%02x status=%u seq=%u\n", a.acked_type, a.status, a.seq_echo);
		break;
	}
	case M0P_ERROR: {
		struct m0p_error e;

		m0p_unpack_error(fr->payload, &e);
		printf("ERROR      t=%u us code=0x%02x sub=%u detail=%u\n", e.t_m0_us, e.code, e.sub, e.detail);
		break;
	}
	case M0P_TIME_SYNC_RESP: {
		struct m0p_time_sync_resp r;

		m0p_unpack_time_sync_resp(fr->payload, &r);
		printf("SYNC_RESP  t=%u us echo=%llu\n", r.t_m0_us, (unsigned long long)r.t_a7_echo);
		break;
	}
	default:
		printf("type 0x%02x seq %u len %u\n", fr->type, fr->seq, fr->len);
	}
}

static int cmd_ping(void)
{
	uint8_t buf[M0P_MAX_FRAME + 16];
	struct m0p_frame fr;
	uint64_t t0 = now_ns();

	if (send_frame(M0P_PING, NULL, 0) < 0)
		return 1;
	while (now_ns() - t0 < 500000000ull) {
		if (recv_frame(100, &fr, buf) > 0 && fr.type == M0P_TELEMETRY) {
			printf("round trip %.0f us: ", (double)(now_ns() - t0) / 1000.0);
			print_frame(&fr);
			return 0;
		}
	}
	fprintf(stderr, "m0ctl: no answer to PING in 500 ms\n");
	return 1;
}

static int cmd_sync(int rounds)
{
	uint8_t buf[M0P_MAX_FRAME + 16], p[M0P_LEN_TIME_SYNC];
	struct m0p_frame fr;
	double best_rtt = 1e18, best_off = 0;
	uint32_t echo = 0;
	int ok = 0;

	for (int i = 0; i < rounds; i++) {
		struct m0p_time_sync ts = { .t_a7_ns = now_ns(), .t_m0_echo = echo };
		uint64_t t1 = ts.t_a7_ns;

		m0p_pack_time_sync(p, &ts);
		if (send_frame(M0P_TIME_SYNC, p, sizeof p) < 0)
			return 1;
		while (now_ns() - t1 < 200000000ull) {
			if (recv_frame(50, &fr, buf) > 0 && fr.type == M0P_TIME_SYNC_RESP) {
				struct m0p_time_sync_resp r;
				uint64_t t4 = now_ns();
				double rtt, off;

				m0p_unpack_time_sync_resp(fr.payload, &r);
				if (r.t_a7_echo != t1)
					continue;
				echo = r.t_m0_us;
				rtt = (double)(t4 - t1) / 1000.0;
				off = (double)r.t_m0_us - (double)(t1 + t4) / 2000.0;
				printf("round %d: rtt %.0f us, offset (m0 - a7) %.0f us\n", i, rtt, off);
				if (rtt < best_rtt) {
					best_rtt = rtt;
					best_off = off;
				}
				ok++;
				break;
			}
		}
		usleep(100000);
	}
	if (!ok) {
		fprintf(stderr, "m0ctl: no TIME_SYNC_RESP\n");
		return 1;
	}
	printf("%d/%d answered; best rtt %.0f us, offset %.0f us\n", ok, rounds, best_rtt, best_off);
	return 0;
}

static int cmd_watch(int mask, int mode, int seconds)
{
	uint8_t buf[M0P_MAX_FRAME + 16], p[8];
	struct m0p_frame fr;
	struct m0p_config c = { 7, 2, 3, 0, (uint8_t)mask, 10, 0, 0 };
	struct m0p_start_acq s = { 0x02, (uint8_t)mode, M0P_IMU_OFF };
	unsigned long counts[256] = { 0 };
	uint64_t t0 = now_ns(), last_ping = t0;

	m0p_pack_config(p, &c);
	if (send_frame(M0P_CONFIG, p, M0P_LEN_CONFIG) < 0)
		return 1;
	m0p_pack_start_acq(p, &s);
	if (send_frame(M0P_START_ACQ, p, M0P_LEN_START_ACQ) < 0)
		return 1;
	while (now_ns() - t0 < (uint64_t)seconds * 1000000000ull) {
		if (now_ns() - last_ping > 1000000000ull) {
			send_frame(M0P_PING, NULL, 0); /* keeps the M0 streaming */
			last_ping = now_ns();
		}
		if (recv_frame(100, &fr, buf) > 0) {
			counts[fr.type]++;
			print_frame(&fr);
		}
	}
	send_frame(M0P_STOP, NULL, 0);
	usleep(50000);
	while (recv_frame(50, &fr, buf) > 0)
		counts[fr.type]++;
	printf("frames: telemetry %lu, encoder %lu, ack %lu, error %lu; bad %lu, seq gaps %lu\n",
	       counts[M0P_TELEMETRY], counts[M0P_ENCODER_TICK], counts[M0P_ACK_M0],
	       counts[M0P_ERROR], bad, gaps);
	return bad ? 1 : 0;
}

int main(int argc, char **argv)
{
	const char *dev = NULL;
	int i = 1, mask = 0x0F, mode = 2, seconds = 10;

	if (i + 1 < argc && !strcmp(argv[i], "-d")) {
		dev = argv[i + 1];
		i += 2;
	}
	if (i >= argc) {
		fprintf(stderr, "usage: m0ctl [-d /dev/rpmsgN] ping | sync [rounds] | "
				"watch [-e mask] [-m mode] [-t seconds]\n");
		return 2;
	}
	if (!dev)
		dev = find_dev();
	fd = open(dev, O_RDWR);
	if (fd < 0) {
		fprintf(stderr, "m0ctl: %s: %s (is the M0 running? see firmware/m0/README.md)\n", dev,
			strerror(errno));
		return 1;
	}
	if (!strcmp(argv[i], "ping"))
		return cmd_ping();
	if (!strcmp(argv[i], "sync"))
		return cmd_sync(i + 1 < argc ? atoi(argv[i + 1]) : 10);
	if (!strcmp(argv[i], "watch")) {
		for (i++; i + 1 < argc; i += 2) {
			if (!strcmp(argv[i], "-e"))
				mask = (int)strtol(argv[i + 1], NULL, 0);
			else if (!strcmp(argv[i], "-m"))
				mode = atoi(argv[i + 1]);
			else if (!strcmp(argv[i], "-t"))
				seconds = atoi(argv[i + 1]);
		}
		return cmd_watch(mask, mode, seconds);
	}
	fprintf(stderr, "m0ctl: unknown command %s\n", argv[i]);
	return 2;
}
