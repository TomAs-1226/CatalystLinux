/* SPDX-License-Identifier: MIT */
/*
 * Quadrature decoding, pure code (no RTOS, no hardware): built into the
 * firmware and into the host unit tests.
 *
 * Inputs are 2-bit states, bit 0 = channel A, bit 1 = channel B. "Forward"
 * means A leads B: 00 -> 01 -> 11 -> 10 -> 00, which counts up. Counts are
 * kept in x4 (every edge); x2/x1 are derived when reporting.
 */
#ifndef M0_ENC_H
#define M0_ENC_H

#include <stdint.h>

struct enc {
	uint8_t ab;            /* last state */
	int8_t dir;            /* +1 / -1 of the last legal edge, 0 = none yet */
	uint8_t same_dir;      /* consecutive edges in direction dir, capped at 4 */
	uint8_t hist_i;
	int32_t count;         /* x4 count since reset, wraps */
	uint32_t illegal;      /* transitions that skipped a state (both pins changed) */
	uint32_t last_edge_t;  /* timer ticks of the last edge */
	uint32_t cycle_ticks;  /* duration of the last full cycle (4 edges), 0 = unknown */
	uint32_t hist[4];      /* times of the last 4 edges */
};

void enc_reset(struct enc *e, uint8_t ab);

/* Feed a new pin state seen at timer tick t (only call when ab != e->ab
 * matters; calling it with the same state is a cheap no-op). Returns the
 * count change: +1, -1, 0 (no change) or 2 (illegal transition). */
int enc_edge(struct enc *e, uint8_t ab, uint32_t t);

/* The count in the requested mode: 0 = x1, 1 = x2, 2 = x4. Floors (an
 * arithmetic shift), so a half-finished cycle does not count yet. */
int32_t enc_scaled(int32_t count_x4, uint8_t mode);

/* The period of the last complete quadrature cycle in microseconds, as of
 * timer tick now: 0 if unknown, if the direction just changed, or if the
 * last edge is older than 65.535 ms (stopped or slower than ~15 cycles/s).
 * Saturates at 0xFFFF. */
uint16_t enc_period_us(const struct enc *e, uint32_t now, uint32_t ticks_per_us);

#endif /* M0_ENC_H */
