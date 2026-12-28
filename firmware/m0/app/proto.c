/* SPDX-License-Identifier: MIT */
/* The A7 <-> M0 frame codec; see proto.h. */
#include "proto.h"

uint16_t m0p_crc16(uint16_t crc, const uint8_t *p, size_t n)
{
	while (n--) {
		crc ^= (uint16_t)((uint16_t)*p++ << 8);
		for (int i = 0; i < 8; i++)
			crc = (crc & 0x8000u) ? (uint16_t)((crc << 1) ^ 0x1021u) : (uint16_t)(crc << 1);
	}
	return crc;
}

int m0p_payload_len(uint8_t type)
{
	switch (type) {
	case M0P_START_ACQ: return M0P_LEN_START_ACQ;
	case M0P_STOP: return M0P_LEN_STOP;
	case M0P_CONFIG: return M0P_LEN_CONFIG;
	case M0P_ACK: return M0P_LEN_ACK;
	case M0P_TIME_SYNC: return M0P_LEN_TIME_SYNC;
	case M0P_PING: return M0P_LEN_PING;
	case M0P_IMU_SAMPLE: return M0P_LEN_IMU_SAMPLE;
	case M0P_ENCODER_TICK: return M0P_LEN_ENCODER_TICK;
	case M0P_TELEMETRY: return M0P_LEN_TELEMETRY;
	case M0P_ERROR: return M0P_LEN_ERROR;
	case M0P_ACK_M0: return M0P_LEN_ACK;
	case M0P_TIME_SYNC_RESP: return M0P_LEN_TIME_SYNC_RESP;
	default: return -1;
	}
}

/* ---- little-endian helpers ------------------------------------------------ */

static void put16(uint8_t *o, uint16_t v)
{
	o[0] = (uint8_t)v;
	o[1] = (uint8_t)(v >> 8);
}

static void put32(uint8_t *o, uint32_t v)
{
	o[0] = (uint8_t)v;
	o[1] = (uint8_t)(v >> 8);
	o[2] = (uint8_t)(v >> 16);
	o[3] = (uint8_t)(v >> 24);
}

static void put64(uint8_t *o, uint64_t v)
{
	put32(o, (uint32_t)v);
	put32(o + 4, (uint32_t)(v >> 32));
}

static uint16_t get16(const uint8_t *p)
{
	return (uint16_t)(p[0] | (uint16_t)p[1] << 8);
}

static uint32_t get32(const uint8_t *p)
{
	return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static uint64_t get64(const uint8_t *p)
{
	return (uint64_t)get32(p) | (uint64_t)get32(p + 4) << 32;
}

/* ---- frames ------------------------------------------------------------- */

size_t m0p_encode(uint8_t *out, size_t cap, uint8_t type, uint16_t seq,
		  const uint8_t *payload, uint16_t len)
{
	int want = m0p_payload_len(type);
	size_t total = (size_t)M0P_HEADER_LEN + len;
	uint16_t crc;

	if (want < 0 || (uint16_t)want != len || len > M0P_MAX_PAYLOAD || cap < total)
		return 0;
	out[0] = M0P_MAGIC0;
	out[1] = M0P_MAGIC1;
	out[2] = M0P_VERSION;
	out[3] = type;
	put16(out + 4, seq);
	put16(out + 6, len);
	for (uint16_t i = 0; i < len; i++)
		out[M0P_HEADER_LEN + i] = payload[i];
	crc = m0p_crc16(0xFFFFu, out, 8);
	crc = m0p_crc16(crc, out + M0P_HEADER_LEN, len);
	put16(out + 8, crc);
	return total;
}

int m0p_decode(const uint8_t *buf, size_t len, struct m0p_frame *f)
{
	uint16_t plen, crc;
	int want;

	if (len < M0P_HEADER_LEN)
		return M0P_E_TRUNCATED;
	if (buf[0] != M0P_MAGIC0 || buf[1] != M0P_MAGIC1)
		return M0P_E_MAGIC;
	if (buf[2] != M0P_VERSION)
		return M0P_E_VERSION;
	want = m0p_payload_len(buf[3]);
	if (want < 0)
		return M0P_E_TYPE;
	plen = get16(buf + 6);
	if (plen > M0P_MAX_PAYLOAD || len != (size_t)M0P_HEADER_LEN + plen)
		return M0P_E_LENGTH;
	crc = m0p_crc16(0xFFFFu, buf, 8);
	crc = m0p_crc16(crc, buf + M0P_HEADER_LEN, plen);
	if (crc != get16(buf + 8))
		return M0P_E_CHECKSUM;
	if (plen != (uint16_t)want)
		return M0P_E_PAYLOAD;
	f->type = buf[3];
	f->seq = get16(buf + 4);
	f->len = plen;
	f->payload = buf + M0P_HEADER_LEN;
	return M0P_OK;
}

/* ---- payloads ------------------------------------------------------------ */

void m0p_pack_start_acq(uint8_t *o, const struct m0p_start_acq *v)
{
	o[0] = v->sources;
	o[1] = v->enc_mode;
	put16(o + 2, v->imu_hz);
}

void m0p_unpack_start_acq(const uint8_t *p, struct m0p_start_acq *v)
{
	v->sources = p[0];
	v->enc_mode = p[1];
	v->imu_hz = get16(p + 2);
}

void m0p_pack_config(uint8_t *o, const struct m0p_config *v)
{
	o[0] = v->imu_odr;
	o[1] = v->fs_accel;
	o[2] = v->fs_gyro;
	o[3] = v->imu_lpf;
	o[4] = v->enc_mask;
	o[5] = v->telemetry_hz;
	o[6] = v->reserved0;
	o[7] = v->reserved1;
}

void m0p_unpack_config(const uint8_t *p, struct m0p_config *v)
{
	v->imu_odr = p[0];
	v->fs_accel = p[1];
	v->fs_gyro = p[2];
	v->imu_lpf = p[3];
	v->enc_mask = p[4];
	v->telemetry_hz = p[5];
	v->reserved0 = p[6];
	v->reserved1 = p[7];
}

void m0p_pack_ack(uint8_t *o, const struct m0p_ack *v)
{
	o[0] = v->acked_type;
	o[1] = v->status;
	put16(o + 2, v->seq_echo);
}

void m0p_unpack_ack(const uint8_t *p, struct m0p_ack *v)
{
	v->acked_type = p[0];
	v->status = p[1];
	v->seq_echo = get16(p + 2);
}

void m0p_pack_time_sync(uint8_t *o, const struct m0p_time_sync *v)
{
	put64(o, v->t_a7_ns);
	put32(o + 8, v->t_m0_echo);
}

void m0p_unpack_time_sync(const uint8_t *p, struct m0p_time_sync *v)
{
	v->t_a7_ns = get64(p);
	v->t_m0_echo = get32(p + 8);
}

void m0p_pack_imu_sample(uint8_t *o, const struct m0p_imu_sample *v)
{
	put32(o + 0, v->t_m0_us);
	put16(o + 4, v->seq);
	put32(o + 6, (uint32_t)v->accel_x);
	put32(o + 10, (uint32_t)v->accel_y);
	put32(o + 14, (uint32_t)v->accel_z);
	put32(o + 18, (uint32_t)v->gyro_x);
	put32(o + 22, (uint32_t)v->gyro_y);
	put32(o + 26, (uint32_t)v->gyro_z);
	put16(o + 30, (uint16_t)v->temp_c);
	put16(o + 32, v->flags);
}

void m0p_unpack_imu_sample(const uint8_t *p, struct m0p_imu_sample *v)
{
	v->t_m0_us = get32(p + 0);
	v->seq = get16(p + 4);
	v->accel_x = (int32_t)get32(p + 6);
	v->accel_y = (int32_t)get32(p + 10);
	v->accel_z = (int32_t)get32(p + 14);
	v->gyro_x = (int32_t)get32(p + 18);
	v->gyro_y = (int32_t)get32(p + 22);
	v->gyro_z = (int32_t)get32(p + 26);
	v->temp_c = (int16_t)get16(p + 30);
	v->flags = get16(p + 32);
}

void m0p_pack_encoder_tick(uint8_t *o, const struct m0p_encoder_tick *v)
{
	put32(o + 0, v->t_m0_us);
	o[4] = v->encoder_id;
	o[5] = v->flags;
	put32(o + 6, (uint32_t)v->delta);
	put32(o + 10, (uint32_t)v->position);
	put16(o + 14, v->period_us);
}

void m0p_unpack_encoder_tick(const uint8_t *p, struct m0p_encoder_tick *v)
{
	v->t_m0_us = get32(p + 0);
	v->encoder_id = p[4];
	v->flags = p[5];
	v->delta = (int32_t)get32(p + 6);
	v->position = (int32_t)get32(p + 10);
	v->period_us = get16(p + 14);
}

void m0p_pack_telemetry(uint8_t *o, const struct m0p_telemetry *v)
{
	put32(o + 0, v->t_m0_us);
	o[4] = v->state;
	o[5] = v->cpu_load_pct;
	put16(o + 6, v->imu_hz);
	put16(o + 8, v->enc_hz);
	put16(o + 10, v->dropped);
	put16(o + 12, v->overrun);
	put16(o + 14, (uint16_t)v->temp_m0_c);
}

void m0p_unpack_telemetry(const uint8_t *p, struct m0p_telemetry *v)
{
	v->t_m0_us = get32(p + 0);
	v->state = p[4];
	v->cpu_load_pct = p[5];
	v->imu_hz = get16(p + 6);
	v->enc_hz = get16(p + 8);
	v->dropped = get16(p + 10);
	v->overrun = get16(p + 12);
	v->temp_m0_c = (int16_t)get16(p + 14);
}

void m0p_pack_error(uint8_t *o, const struct m0p_error *v)
{
	put32(o + 0, v->t_m0_us);
	o[4] = v->code;
	o[5] = v->sub;
	put16(o + 6, v->detail);
}

void m0p_unpack_error(const uint8_t *p, struct m0p_error *v)
{
	v->t_m0_us = get32(p + 0);
	v->code = p[4];
	v->sub = p[5];
	v->detail = get16(p + 6);
}

void m0p_pack_time_sync_resp(uint8_t *o, const struct m0p_time_sync_resp *v)
{
	put32(o + 0, v->t_m0_us);
	put64(o + 4, v->t_a7_echo);
}

void m0p_unpack_time_sync_resp(const uint8_t *p, struct m0p_time_sync_resp *v)
{
	v->t_m0_us = get32(p + 0);
	v->t_a7_echo = get64(p + 4);
}
