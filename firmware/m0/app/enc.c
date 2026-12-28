/* SPDX-License-Identifier: MIT */
#include "enc.h"

/* [previous state << 2 | new state] -> count change; 2 = illegal. */
static const int8_t qdec[16] = {
	/* prev 00 */  0, +1, -1,  2,
	/* prev 01 */ -1,  0,  2, +1,
	/* prev 10 */ +1,  2,  0, -1,
	/* prev 11 */  2, -1, +1,  0,
};

void enc_reset(struct enc *e, uint8_t ab)
{
	e->ab = ab & 3u;
	e->dir = 0;
	e->same_dir = 0;
	e->hist_i = 0;
	e->count = 0;
	e->illegal = 0;
	e->last_edge_t = 0;
	e->cycle_ticks = 0;
	for (int i = 0; i < 4; i++)
		e->hist[i] = 0;
}

int enc_edge(struct enc *e, uint8_t ab, uint32_t t)
{
	int d;

	ab &= 3u;
	d = qdec[(e->ab << 2) | ab];
	e->ab = ab;
	if (d == 0)
		return 0;
	if (d == 2) {
		/* A state was missed: the count is now off by two in an unknown
		 * direction. Count it and restart the speed estimate. */
		e->illegal++;
		e->same_dir = 0;
		e->cycle_ticks = 0;
		e->last_edge_t = t;
		return 2;
	}
	e->count += d;
	if (d != e->dir) {
		e->dir = (int8_t)d;
		e->same_dir = 0;
		e->cycle_ticks = 0;
	}
	/* hist[hist_i] is the oldest of the last four edges. */
	if (e->same_dir >= 4)
		e->cycle_ticks = t - e->hist[e->hist_i];
	else
		e->same_dir++;
	e->hist[e->hist_i] = t;
	e->hist_i = (uint8_t)((e->hist_i + 1u) & 3u);
	e->last_edge_t = t;
	return d;
}

int32_t enc_scaled(int32_t count_x4, uint8_t mode)
{
	if (mode >= 2)
		return count_x4;
	/* Arithmetic shift right (floor) without relying on implementation-
	 * defined behaviour for negative numbers. */
	if (count_x4 >= 0)
		return count_x4 >> (2 - mode);
	return -(int32_t)((uint32_t)(-(int64_t)count_x4 + ((1 << (2 - mode)) - 1)) >> (2 - mode));
}

uint16_t enc_period_us(const struct enc *e, uint32_t now, uint32_t ticks_per_us)
{
	uint32_t us;

	if (e->cycle_ticks == 0 || ticks_per_us == 0)
		return 0;
	/* An edge newer than `now` (sampled after it) has age 0. */
	if ((int32_t)(now - e->last_edge_t) > 0 &&
	    (now - e->last_edge_t) / ticks_per_us > 65535u)
		return 0;
	us = e->cycle_ticks / ticks_per_us;
	if (us > 0xFFFFu)
		return 0xFFFFu;
	return (uint16_t)(us ? us : 1u);
}
