/* SPDX-License-Identifier: Apache-2.0 */
/* Catalyst Arc M0 board layer: time base, tick, status page, mailbox. */
#ifndef CATM0_BOARD_H
#define CATM0_BOARD_H

#include <stdint.h>
#include "catalyst_m0_abi.h"

/* SysTick runs at BOARD_SAMPLE_HZ; every BOARD_SAMPLE_DIV-th interrupt is an
 * RT-Thread tick (1 kHz). The other interrupts only sample the encoder pins,
 * which guarantees at least BOARD_SAMPLE_HZ samples per second whatever the
 * threads are doing (the idle loop samples far more often when it can). */
#define BOARD_SAMPLE_HZ   20000u
#define BOARD_SAMPLE_DIV  (BOARD_SAMPLE_HZ / 1000u)

#define g_status ((volatile struct catm0_status *)CATM0_STATUS_PHYS)

/* ---- time base (TIMER0 channel 5) ---- */
/* Free-running 32-bit tick count, always counting up, timer_hz per second. */
uint32_t tb_ticks(void);
/* Microseconds since boot, wraps after ~71.6 minutes. Must be called at
 * least once every 2^32 timer ticks (179 s at 24 MHz); the 1 kHz task does. */
uint32_t tb_now_us(void);
/* Timer ticks per microsecond (24 for the 24 MHz the loader sets up). */
extern uint32_t tb_ticks_per_us;

/* ---- status page ---- */
void board_set_state(uint32_t state);
uint32_t board_state(void);      /* the state without a watchdog stall on top */
void board_set_stalled(int on);  /* show / clear CATM0_ST_STALLED */
void board_systick_priority(void);

/* Implemented by the application, called from the SysTick interrupt at
 * BOARD_SAMPLE_HZ (and from the idle hook) to sample the encoder pins. */
void app_fast_sample(void);
/* Implemented by the application, called once per 1 ms RT-Thread tick from
 * the SysTick interrupt: the software watchdog lives there. */
void app_tick_check(void);

/* ---- mailbox ---- */
enum mbox_event {
	MBOX_NONE = 0,
	MBOX_KICK,   /* cmd = link id, data = "RMSG": vrings have news */
	MBOX_REMOVE, /* cmd = 0, data = 0: Linux tore its rpmsg device down */
	MBOX_OTHER,  /* anything else: logged and ignored */
};
/* Fetch and acknowledge one Linux -> M0 mailbox message, if one is pending. */
enum mbox_event mbox_poll(uint32_t *cmd, uint32_t *data);
/* Is a Linux -> M0 message pending? Cheap: one register read. */
int mbox_pending(void);
/* Tell Linux: queue 0 = "new buffers for you", queue 1 = "I consumed
 * yours". Coalesces: if Linux has not taken the last notification of that
 * kind yet, it will see our ring update when it does. */
void mbox_notify(uint32_t queue);

#endif /* CATM0_BOARD_H */
