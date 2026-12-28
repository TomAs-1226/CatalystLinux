/* SPDX-License-Identifier: MIT */
/*
 * Host unit tests for the M0 frame codec (app/proto.c) and the quadrature
 * decoder (app/enc.c). Built with the host's gcc by `build.sh --test`.
 *
 * The known-answer frames below were computed independently (a separate
 * Python CRC) and are the same bytes userland/crates/m0-link produces; the
 * shared vector list (vectors[]) is also printed with --emit so
 * tests/xcheck (Rust, linking m0-link itself) can check both directions.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "proto.h"
#include "enc.h"

static int failures, checks;

#define CHECK(cond) do { checks++; if (!(cond)) { failures++; \
	fprintf(stderr, "%s:%d: CHECK failed: %s\n", __FILE__, __LINE__, #cond); } } while (0)

static size_t from_hex(const char *hex, uint8_t *out)
{
	size_t n = 0;
	unsigned v;

	while (hex[0] && hex[1] && sscanf(hex, "%2x", &v) == 1) {
		out[n++] = (uint8_t)v;
		hex += 2;
	}
	return n;
}

static void to_hex(const uint8_t *p, size_t n, char *out)
{
	for (size_t i = 0; i < n; i++)
		sprintf(out + 2 * i, "%02x", p[i]);
	out[2 * n] = 0;
}

/* ---- CRC ------------------------------------------------------------------------ */

static void test_crc(void)
{
	CHECK(m0p_crc16(0xFFFF, (const uint8_t *)"123456789", 9) == 0x29B1);
	CHECK(m0p_crc16(0xFFFF, (const uint8_t *)"", 0) == 0xFFFF);
	CHECK(m0p_crc16(0xFFFF, (const uint8_t *)"A", 1) == 0xB915);
	/* Incremental == one-shot (the codec CRCs header and payload separately). */
	CHECK(m0p_crc16(m0p_crc16(0xFFFF, (const uint8_t *)"1234", 4), (const uint8_t *)"56789", 5) == 0x29B1);
}

/* ---- the shared vectors ----------------------------------------------------------- */

struct vec {
	const char *name;
	uint8_t type;
	uint16_t seq;
	uint8_t payload[M0P_MAX_PAYLOAD];
	uint16_t len;
};

static struct vec vectors[12];
static int nvec;

static void add(const char *name, uint8_t type, uint16_t seq, const uint8_t *p, uint16_t len)
{
	struct vec *v = &vectors[nvec++];

	v->name = name;
	v->type = type;
	v->seq = seq;
	v->len = len;
	if (len)
		memcpy(v->payload, p, len);
}

static void build_vectors(void)
{
	uint8_t b[64];

	{ struct m0p_start_acq s = { 0x03, 2, M0P_IMU_OFF };
	  m0p_pack_start_acq(b, &s); add("start_acq", M0P_START_ACQ, 0, b, M0P_LEN_START_ACQ); }
	add("stop", M0P_STOP, 1, NULL, 0);
	{ struct m0p_config c = { 7, 2, 3, 1, 0x0F, 10, 0, 0 };
	  m0p_pack_config(b, &c); add("config", M0P_CONFIG, 2, b, M0P_LEN_CONFIG); }
	{ struct m0p_ack a = { 0x03, 0, 7 };
	  m0p_pack_ack(b, &a); add("ack", M0P_ACK, 3, b, M0P_LEN_ACK); }
	{ struct m0p_time_sync t = { 1700000000123456789ull, 99 };
	  m0p_pack_time_sync(b, &t); add("time_sync", M0P_TIME_SYNC, 4, b, M0P_LEN_TIME_SYNC); }
	add("ping", M0P_PING, 5, NULL, 0);
	{ struct m0p_imu_sample s = { 0xDEADBEEFu, 0x1234, 9807, -100, 100000, 100000, -250000, 50000, 3150, 3 };
	  m0p_pack_imu_sample(b, &s); add("imu_sample", M0P_IMU_SAMPLE, 42, b, M0P_LEN_IMU_SAMPLE); }
	{ struct m0p_encoder_tick e = { 1, 2, 1, -3, 4, 5 };
	  m0p_pack_encoder_tick(b, &e); add("encoder_tick", M0P_ENCODER_TICK, 7, b, M0P_LEN_ENCODER_TICK); }
	{ struct m0p_telemetry t = { 1, 1, 60, 200, 50, 2, 3, -32768 };
	  m0p_pack_telemetry(b, &t); add("telemetry", M0P_TELEMETRY, 8, b, M0P_LEN_TELEMETRY); }
	{ struct m0p_error e = { 1, 0x01, 0, 0x6A };
	  m0p_pack_error(b, &e); add("error", M0P_ERROR, 9, b, M0P_LEN_ERROR); }
	{ struct m0p_ack a = { 0x01, 2, 0xBEEF };
	  m0p_pack_ack(b, &a); add("ack_m0", M0P_ACK_M0, 10, b, M0P_LEN_ACK); }
	{ struct m0p_time_sync_resp r = { 123, 456 };
	  m0p_pack_time_sync_resp(b, &r); add("time_sync_resp", M0P_TIME_SYNC_RESP, 0xFFFF, b, M0P_LEN_TIME_SYNC_RESP); }
}

static void test_known_frames(void)
{
	/* Independently computed (see the file comment). */
	static const struct { const char *name, *hex; } kat[] = {
		{ "ping",         "4d3001060500000067fc" },
		{ "start_acq",    "4d3001010000040083d90302ffff" },
		{ "encoder_tick", "4d300182070010000af6010000000201fdffffff040000000500" },
	};
	uint8_t want[M0P_MAX_FRAME], got[M0P_MAX_FRAME];

	for (size_t k = 0; k < sizeof kat / sizeof kat[0]; k++) {
		for (int i = 0; i < nvec; i++) {
			struct vec *v = &vectors[i];
			size_t wn, gn;

			if (strcmp(v->name, kat[k].name))
				continue;
			wn = from_hex(kat[k].hex, want);
			gn = m0p_encode(got, sizeof got, v->type, v->seq, v->payload, v->len);
			CHECK(gn == wn && memcmp(got, want, wn) == 0);
		}
	}
}

static void test_roundtrip(void)
{
	uint8_t f[M0P_MAX_FRAME];

	for (int i = 0; i < nvec; i++) {
		struct vec *v = &vectors[i];
		struct m0p_frame fr;
		size_t n = m0p_encode(f, sizeof f, v->type, v->seq, v->payload, v->len);

		CHECK(n == M0P_HEADER_LEN + v->len);
		CHECK(m0p_decode(f, n, &fr) == M0P_OK);
		CHECK(fr.type == v->type && fr.seq == v->seq && fr.len == v->len);
		CHECK(v->len == 0 || memcmp(fr.payload, v->payload, v->len) == 0);
	}

	/* Field-level round trips (pack -> unpack). */
	{
		struct m0p_imu_sample a = { 0xDEADBEEFu, 0x1234, 9807, -100, 100000, 100000, -250000, 50000, -3150, 0xFFFF }, b;
		uint8_t p[M0P_LEN_IMU_SAMPLE];

		m0p_pack_imu_sample(p, &a);
		m0p_unpack_imu_sample(p, &b);
		CHECK(memcmp(&a, &b, sizeof a) == 0);
	}
	{
		struct m0p_encoder_tick a = { 0xFFFFFFFFu, 3, 1, INT32_MIN, INT32_MAX, 0xFFFF }, b;
		uint8_t p[M0P_LEN_ENCODER_TICK];

		m0p_pack_encoder_tick(p, &a);
		m0p_unpack_encoder_tick(p, &b);
		CHECK(a.t_m0_us == b.t_m0_us && a.encoder_id == b.encoder_id && a.flags == b.flags &&
		      a.delta == b.delta && a.position == b.position && a.period_us == b.period_us);
	}
	{
		struct m0p_time_sync a = { 0xFEDCBA9876543210ull, 0x01020304 }, b;
		struct m0p_time_sync_resp c = { 7, 0x8000000000000001ull }, d;
		uint8_t p[12];

		m0p_pack_time_sync(p, &a);
		m0p_unpack_time_sync(p, &b);
		CHECK(a.t_a7_ns == b.t_a7_ns && a.t_m0_echo == b.t_m0_echo);
		CHECK(p[0] == 0x10 && p[7] == 0xFE && p[8] == 0x04); /* little-endian on the wire */
		m0p_pack_time_sync_resp(p, &c);
		m0p_unpack_time_sync_resp(p, &d);
		CHECK(c.t_m0_us == d.t_m0_us && c.t_a7_echo == d.t_a7_echo);
	}
	{
		struct m0p_telemetry a = { 5, 2, 99, 6667, 20000, 0xFFFF, 1, -32768 }, b;
		uint8_t p[M0P_LEN_TELEMETRY];

		m0p_pack_telemetry(p, &a);
		m0p_unpack_telemetry(p, &b);
		CHECK(a.t_m0_us == b.t_m0_us && a.state == b.state && a.imu_hz == b.imu_hz &&
		      a.enc_hz == b.enc_hz && a.cpu_load_pct == b.cpu_load_pct && a.dropped == b.dropped &&
		      a.overrun == b.overrun && a.temp_m0_c == b.temp_m0_c);
		CHECK(p[14] == 0x00 && p[15] == 0x80);
		CHECK(p[6] == 0x0B && p[7] == 0x1A); /* imu_hz 6667, u16 little-endian */
	}
}

static void test_rejects(void)
{
	uint8_t f[M0P_MAX_FRAME + 8], g[M0P_MAX_FRAME + 8];
	struct m0p_frame fr;
	struct vec *ping = &vectors[5], *imu = &vectors[6];
	size_t n;

	n = m0p_encode(f, sizeof f, ping->type, ping->seq, NULL, 0);
	memcpy(g, f, n); g[0] = 0;
	CHECK(m0p_decode(g, n, &fr) == M0P_E_MAGIC);
	memcpy(g, f, n); g[2] = 2;
	CHECK(m0p_decode(g, n, &fr) == M0P_E_VERSION);
	memcpy(g, f, n); g[3] = 0x7F;
	CHECK(m0p_decode(g, n, &fr) == M0P_E_TYPE);
	memcpy(g, f, n); g[9] ^= 0xFF;
	CHECK(m0p_decode(g, n, &fr) == M0P_E_CHECKSUM);
	CHECK(m0p_decode(f, M0P_HEADER_LEN - 1, &fr) == M0P_E_TRUNCATED);

	n = m0p_encode(f, sizeof f, imu->type, imu->seq, imu->payload, imu->len);
	CHECK(m0p_decode(f, n - 1, &fr) == M0P_E_LENGTH);
	memcpy(g, f, n); g[n] = 0;
	CHECK(m0p_decode(g, n + 1, &fr) == M0P_E_LENGTH);
	/* Any single flipped payload bit is caught. */
	for (size_t bit = 0; bit < 8 * imu->len; bit++) {
		memcpy(g, f, n);
		g[M0P_HEADER_LEN + bit / 8] ^= (uint8_t)(1u << (bit % 8));
		if (m0p_decode(g, n, &fr) != M0P_E_CHECKSUM) {
			CHECK(0);
			break;
		}
	}

	/* A well-formed frame whose length does not fit its type: PING with 1 byte. */
	{
		uint8_t h[11] = { 0x4D, 0x30, 1, M0P_PING, 0, 0, 1, 0, 0, 0, 0xAA };
		uint16_t c = m0p_crc16(m0p_crc16(0xFFFF, h, 8), h + 10, 1);

		h[8] = (uint8_t)c;
		h[9] = (uint8_t)(c >> 8);
		CHECK(m0p_decode(h, sizeof h, &fr) == M0P_E_PAYLOAD);
	}
	/* payload_len over the limit. */
	{
		uint8_t h[10] = { 0x4D, 0x30, 1, M0P_PING, 0, 0, 0xE1, 0x01, 0, 0 };

		CHECK(m0p_decode(h, sizeof h, &fr) == M0P_E_LENGTH);
	}

	/* The encoder refuses what the decoder would refuse. */
	CHECK(m0p_encode(f, sizeof f, 0x7F, 0, NULL, 0) == 0);
	CHECK(m0p_encode(f, sizeof f, M0P_PING, 0, imu->payload, 1) == 0);
	CHECK(m0p_encode(f, 5, M0P_PING, 0, NULL, 0) == 0);
}

/* ---- encoder ----------------------------------------------------------------------- */

static void test_encoder(void)
{
	static const uint8_t fwd[4] = { 0, 1, 3, 2 }; /* A leads B */
	struct enc e;
	uint32_t t = 1000;
	int i;

	enc_reset(&e, 0);
	/* Forward 3 full cycles, one edge every 100 ticks. */
	for (i = 1; i <= 12; i++) {
		t += 100;
		CHECK(enc_edge(&e, fwd[i & 3], t) == 1);
	}
	CHECK(e.count == 12 && e.dir == 1 && e.illegal == 0);
	CHECK(e.cycle_ticks == 400);
	CHECK(enc_period_us(&e, t, 24) == 16);     /* 400 ticks at 24 MHz = 16.7 us */
	CHECK(enc_period_us(&e, t + 24u * 70000u, 24) == 0); /* stale after 65 ms */

	/* Backwards: the direction change clears the period until 4 more edges. */
	for (i = 11; i >= 4; i--) {
		t += 200;
		CHECK(enc_edge(&e, fwd[i & 3], t) == -1);
		if (i == 11)
			CHECK(e.cycle_ticks == 0);
	}
	CHECK(e.count == 4 && e.dir == -1 && e.cycle_ticks == 800);

	/* Same state again: nothing. */
	CHECK(enc_edge(&e, e.ab, t + 1) == 0);
	CHECK(e.count == 4);

	/* Skipping a state (both pins changed) is counted, not guessed. */
	{
		uint8_t skip = (uint8_t)(e.ab ^ 3u);

		CHECK(enc_edge(&e, skip, t + 2) == 2);
		CHECK(e.illegal == 1 && e.count == 4 && e.cycle_ticks == 0);
	}

	/* Timer wrap-around inside a cycle. */
	enc_reset(&e, 0);
	t = 0xFFFFFF00u;
	for (i = 1; i <= 5; i++) {
		t += 0x80;
		enc_edge(&e, fwd[i & 3], t);
	}
	CHECK(e.cycle_ticks == 0x200);

	/* Mode scaling floors toward minus infinity. */
	CHECK(enc_scaled(7, 2) == 7);
	CHECK(enc_scaled(7, 1) == 3 && enc_scaled(7, 0) == 1);
	CHECK(enc_scaled(-1, 1) == -1 && enc_scaled(-1, 0) == -1);
	CHECK(enc_scaled(-4, 0) == -1 && enc_scaled(-5, 0) == -2);
	CHECK(enc_scaled(INT32_MIN, 0) == INT32_MIN / 4);

	/* Period saturates rather than wrapping. */
	enc_reset(&e, 0);
	t = 0;
	for (i = 1; i <= 5; i++) {
		t += 24u * 20000u; /* 20 ms per edge: 80 ms per cycle */
		enc_edge(&e, fwd[i & 3], t);
	}
	CHECK(enc_period_us(&e, t, 24) == 0xFFFF);
}

int main(int argc, char **argv)
{
	build_vectors();
	if (argc == 3 && !strcmp(argv[1], "--emit")) {
		FILE *out = fopen(argv[2], "w");
		uint8_t f[M0P_MAX_FRAME];
		char hex[2 * M0P_MAX_FRAME + 1];

		if (!out)
			return 2;
		for (int i = 0; i < nvec; i++) {
			size_t n = m0p_encode(f, sizeof f, vectors[i].type, vectors[i].seq,
					      vectors[i].payload, vectors[i].len);
			to_hex(f, n, hex);
			fprintf(out, "%s %s\n", vectors[i].name, hex);
		}
		fclose(out);
		return 0;
	}
	test_crc();
	test_known_frames();
	test_roundtrip();
	test_rejects();
	test_encoder();
	printf("%d checks, %d failed\n", checks, failures);
	return failures ? 1 : 0;
}
