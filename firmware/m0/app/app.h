/* SPDX-License-Identifier: Apache-2.0 */
/* Catalyst Arc M0 application: what the acquisition side and the link share. */
#ifndef CATM0_APP_H
#define CATM0_APP_H

#include <stdint.h>
#include "proto.h"

/* ---- outgoing frame queue (acquisition -> link thread) ---------------------
 * Holds type + payload; the link thread assigns the frame seq and CRC when it
 * actually sends, so seq numbers go out in order whatever path a frame took. */
#define TXQ_LEN       32u
#define TXQ_MAX_PAYLD 16u /* the biggest thing queued is ENCODER_TICK / TELEMETRY */

int txq_push(uint8_t type, const uint8_t *payload, uint8_t len);

/* ---- link state, owned by app/link.c ---- */
/* True while the rpmsg endpoint is up and the A7 has spoken within the last
 * LINK_A7_SILENCE_MS: only then is anything produced or sent. */
int link_streaming(void);
void link_init(void);
void link_thread_entry(void *arg);
void link_wake(void);
#define LINK_A7_SILENCE_MS 3000u

/* ---- commands, owned by app/app.c ----
 * Handle one good frame from the A7. reply() sends a frame right away (the
 * link thread is the caller), falling back to the queue. */
typedef void (*reply_fn)(uint8_t type, const uint8_t *payload, uint8_t len);
void app_handle_frame(const struct m0p_frame *f, reply_fn reply);
/* Build the TELEMETRY payload for now. */
void app_telemetry(uint8_t out[M0P_LEN_TELEMETRY]);
/* Called by the link thread each pass: report a software-watchdog trip once. */
int app_take_watchdog_report(uint16_t *detail);
/* The rpmsg link went away: stop acquiring. */
void app_link_down(void);

/* ACK_M0 status codes (docs/m0-realtime-design.md 2.4.7). */
enum {
	ACK_OK          = 0,
	ACK_BAD_PAYLOAD = 1, /* out-of-range field */
	ACK_UNSUPPORTED = 2, /* a source this firmware does not run (IMU, CAN) */
	ACK_BAD_STATE   = 3,
};

/* ERROR codes and subsystems (2.4.4). */
enum {
	ERR_ENCODER    = 0x03,
	ERR_RPMSG      = 0x04,
	ERR_BAD_CONFIG = 0x05,
	ERR_WATCHDOG   = 0x06,
	ERR_OTHER      = 0xFF,
};
enum { SUB_IMU = 0, SUB_ENC = 1, SUB_RPMSG = 2, SUB_GENERIC = 3 };

#endif /* CATM0_APP_H */
