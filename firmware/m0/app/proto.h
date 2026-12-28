/* SPDX-License-Identifier: MIT */
/*
 * The A7 <-> M0 message protocol, C side. The contract is
 * docs/m0-realtime-design.md section 2; the Rust side is
 * userland/crates/m0-link. Pure code: no RTOS, no hardware, no floating
 * point, no allocation. The same file is built for the M0, for the host unit
 * tests and for m0ctl on the A7.
 *
 * Frame (every multi-byte field little-endian):
 *
 *   0  2  magic        0x4D 0x30 ("M0")
 *   2  1  version      1
 *   3  1  type         enum m0p_type; bit 7 set = M0 -> A7
 *   4  2  seq          per-direction link counter, wraps
 *   6  2  payload_len  <= 480
 *   8  2  checksum     CRC-16/CCITT-FALSE over bytes 0..7, then the payload
 *  10  n  payload
 */
#ifndef M0_PROTO_H
#define M0_PROTO_H

#include <stddef.h>
#include <stdint.h>

#define M0P_MAGIC0      0x4Du
#define M0P_MAGIC1      0x30u
#define M0P_VERSION     1u
#define M0P_HEADER_LEN  10u
#define M0P_MAX_PAYLOAD 480u
#define M0P_MAX_FRAME   (M0P_HEADER_LEN + M0P_MAX_PAYLOAD)

enum m0p_type {
	/* A7 -> M0 */
	M0P_START_ACQ      = 0x01,
	M0P_STOP           = 0x02,
	M0P_CONFIG         = 0x03,
	M0P_ACK            = 0x04,
	M0P_TIME_SYNC      = 0x05,
	M0P_PING           = 0x06,
	/* M0 -> A7 */
	M0P_IMU_SAMPLE     = 0x81,
	M0P_ENCODER_TICK   = 0x82,
	M0P_TELEMETRY      = 0x83,
	M0P_ERROR          = 0x84,
	M0P_ACK_M0         = 0x85,
	M0P_TIME_SYNC_RESP = 0x86,
};

/* Payload sizes, fixed per type (design doc 2.4). */
#define M0P_LEN_START_ACQ      4u
#define M0P_LEN_STOP           0u
#define M0P_LEN_CONFIG         8u
#define M0P_LEN_ACK            4u
#define M0P_LEN_TIME_SYNC      12u
#define M0P_LEN_PING           0u
#define M0P_LEN_IMU_SAMPLE     34u
#define M0P_LEN_ENCODER_TICK   16u
#define M0P_LEN_TELEMETRY      16u
#define M0P_LEN_ERROR          8u
#define M0P_LEN_TIME_SYNC_RESP 12u

/* Why a frame was refused; the same cases as m0-link's DecodeError. */
enum m0p_err {
	M0P_OK            = 0,
	M0P_E_TRUNCATED   = -1, /* shorter than a header */
	M0P_E_MAGIC       = -2,
	M0P_E_VERSION     = -3,
	M0P_E_TYPE        = -4, /* not a known type */
	M0P_E_LENGTH      = -5, /* buffer length != 10 + payload_len, or > 480 */
	M0P_E_CHECKSUM    = -6,
	M0P_E_PAYLOAD     = -7, /* payload_len wrong for the type */
};

struct m0p_frame {
	uint8_t type;
	uint16_t seq;
	uint16_t len;
	const uint8_t *payload; /* points into the decoded buffer */
};

/* ---- payloads ---------------------------------------------------------- */

struct m0p_start_acq {
	uint8_t sources;  /* bit0 IMU, bit1 encoders, bit2 CAN (reserved) */
	uint8_t enc_mode; /* 0 = x1, 1 = x2, 2 = x4 */
	uint16_t imu_hz;  /* 0 = fastest, M0P_IMU_OFF = no IMU */
};

#define M0P_IMU_OFF 0xFFFFu

struct m0p_config {
	uint8_t imu_odr, fs_accel, fs_gyro, imu_lpf;
	uint8_t enc_mask;     /* bits 0..3 */
	uint8_t telemetry_hz; /* 0 = off */
	uint8_t reserved0, reserved1;
};

struct m0p_ack {
	uint8_t acked_type;
	uint8_t status;
	uint16_t seq_echo;
};

struct m0p_time_sync {
	uint64_t t_a7_ns;
	uint32_t t_m0_echo;
};

struct m0p_imu_sample {
	uint32_t t_m0_us;
	uint16_t seq;
	int32_t accel_x, accel_y, accel_z; /* m/s^2 x 1000 */
	int32_t gyro_x, gyro_y, gyro_z;    /* rad/s x 100000 */
	int16_t temp_c;                    /* degC x 100 */
	uint16_t flags;
};

struct m0p_encoder_tick {
	uint32_t t_m0_us;
	uint8_t encoder_id;
	uint8_t flags; /* bit0 = moving forward (A leads B) */
	int32_t delta;
	int32_t position;
	uint16_t period_us; /* 0 = unknown */
};

struct m0p_telemetry {
	uint32_t t_m0_us;
	uint8_t state; /* 0 idle, 1 acquiring, 2 error */
	uint8_t cpu_load_pct;
	uint16_t imu_hz, enc_hz;
	uint16_t dropped, overrun;
	int16_t temp_m0_c;
};

struct m0p_error {
	uint32_t t_m0_us;
	uint8_t code, sub;
	uint16_t detail;
};

struct m0p_time_sync_resp {
	uint32_t t_m0_us;
	uint64_t t_a7_echo;
};

/* ---- functions ----------------------------------------------------------- */

/* CRC-16/CCITT-FALSE: poly 0x1021, MSB first, no reflection, no final XOR.
 * Start a new CRC with crc = 0xFFFF. m0p_crc16(0xFFFF, "123456789", 9) == 0x29B1. */
uint16_t m0p_crc16(uint16_t crc, const uint8_t *p, size_t n);

/* The payload size a type must have, or -1 for an unknown type. */
int m0p_payload_len(uint8_t type);

/* Write a whole frame into out[cap]. Returns the frame length, or 0 if the
 * type is unknown, len does not match the type, or cap is too small. */
size_t m0p_encode(uint8_t *out, size_t cap, uint8_t type, uint16_t seq,
		  const uint8_t *payload, uint16_t len);

/* Check and split a frame; returns M0P_OK or a negative enum m0p_err. */
int m0p_decode(const uint8_t *buf, size_t len, struct m0p_frame *f);

/* Packers write exactly M0P_LEN_<TYPE> bytes; unpackers read them (the caller
 * has already checked the length through m0p_decode). */
void m0p_pack_start_acq(uint8_t *o, const struct m0p_start_acq *v);
void m0p_pack_config(uint8_t *o, const struct m0p_config *v);
void m0p_pack_ack(uint8_t *o, const struct m0p_ack *v);
void m0p_pack_time_sync(uint8_t *o, const struct m0p_time_sync *v);
void m0p_pack_imu_sample(uint8_t *o, const struct m0p_imu_sample *v);
void m0p_pack_encoder_tick(uint8_t *o, const struct m0p_encoder_tick *v);
void m0p_pack_telemetry(uint8_t *o, const struct m0p_telemetry *v);
void m0p_pack_error(uint8_t *o, const struct m0p_error *v);
void m0p_pack_time_sync_resp(uint8_t *o, const struct m0p_time_sync_resp *v);

void m0p_unpack_start_acq(const uint8_t *p, struct m0p_start_acq *v);
void m0p_unpack_config(const uint8_t *p, struct m0p_config *v);
void m0p_unpack_ack(const uint8_t *p, struct m0p_ack *v);
void m0p_unpack_time_sync(const uint8_t *p, struct m0p_time_sync *v);
void m0p_unpack_imu_sample(const uint8_t *p, struct m0p_imu_sample *v);
void m0p_unpack_encoder_tick(const uint8_t *p, struct m0p_encoder_tick *v);
void m0p_unpack_telemetry(const uint8_t *p, struct m0p_telemetry *v);
void m0p_unpack_error(const uint8_t *p, struct m0p_error *v);
void m0p_unpack_time_sync_resp(const uint8_t *p, struct m0p_time_sync_resp *v);

#endif /* M0_PROTO_H */
