/* SPDX-License-Identifier: Apache-2.0 */
/*
 * The few RK3506 registers the Catalyst Arc M0 firmware touches, as seen
 * from the Cortex-M0. Written for this project from register facts; the
 * sources they were checked against are listed in firmware/m0/README.md
 * ("Register facts"). Deliberately small: anything not here, the M0 does not
 * touch.
 *
 * Ownership (docs/m0-realtime-design.md section 1.1): the M0 only
 *   - reads its own TIMER0 channel 5 (programs it once at boot),
 *   - uses mailbox 3 A2B (Linux -> M0) and the B2A halves of mailboxes 0 and 3,
 *   - reads GPIO0's input port (never writes any GPIO register),
 *   - reads/writes the rpmsg vrings and the status page in DDR.
 * Clocks, pin muxing, resets and the watchdogs belong to Linux.
 */
#ifndef RK3506_M0_H
#define RK3506_M0_H

#include <stdint.h>

#define REG32(a) (*(volatile uint32_t *)(uintptr_t)(a))

/* ---- TIMER0 channel 5: the time base ------------------------------------
 * Linux enables its clocks (pclk_timer, clk_timer0_ch5 at 24 MHz) and tells
 * the firmware the rate through the status page; Linux itself uses the ARM
 * arch timer, not this block. */
#define TIMER5_BASE            0xFF255000u
#define TIMER_LOAD_COUNT0      0x00u
#define TIMER_LOAD_COUNT1      0x04u
#define TIMER_CURRENT_VALUE0   0x08u
#define TIMER_CURRENT_VALUE1   0x0Cu
#define TIMER_CONTROLREG       0x10u
#define TIMER_INTSTATUS        0x18u
#define TIMER_CTRL_ENABLE      (1u << 0)
#define TIMER_CTRL_USER_MODE   (1u << 1) /* 0 = free-running */
#define TIMER_CTRL_INT_EN      (1u << 2)

/* ---- Mailbox (Rockchip mailbox v2, one channel per instance) ------------
 * Side A is the A7 cluster, side B the M0. Linux's rpmsg transport sends on
 * mailbox 3 (A2B) and listens on mailbox 0 B2A ("a new buffer for you") and
 * mailbox 3 B2A ("I consumed your buffers"). STATUS bit 0 = pending, write 1
 * to clear. INTEN registers take a write mask in the upper 16 bits; bit 8 of
 * a direction's INTEN is its trigger mode, set by that direction's sender:
 * 1 = the DATA write raises the interrupt (Linux uses that for A2B, writing
 * CMD and DATA in one 64-bit store), 0 = the CMD write does. */
#define MBOX0_BASE             0xFF290000u
#define MBOX3_BASE             0xFF293000u
#define MBOX_A2B_INTEN         0x00u
#define MBOX_A2B_STATUS        0x04u
#define MBOX_A2B_CMD           0x08u
#define MBOX_A2B_DATA          0x0Cu
#define MBOX_B2A_INTEN         0x10u
#define MBOX_B2A_STATUS        0x14u
#define MBOX_B2A_CMD           0x18u
#define MBOX_B2A_DATA          0x1Cu
#define MBOX_VERSION           0x40u
#define MBOX_TRIGGER_MODE      (1u << 8)
#define HIWORD(mask, val)      (((uint32_t)(mask) << 16) | (uint32_t)(val))

/* What Linux's rockchip_rpmsg_mbox driver writes as DATA (cmd = link id). */
#define RPMSG_MBOX_MAGIC       0x524D5347u /* "RMSG" */

/* ---- GPIO0 input port (DI1..DI8 sit on GPIO0_B6..B7 and C0..C5) --------- */
#define GPIO0_BASE             0xFF940000u
#define GPIO_EXT_PORT          0x70u /* bit n = pin n: A0..A7 = 0..7, B = 8..15, C = 16..23 */

/* ---- Cortex-M0 system control space ------------------------------------- */
#define SYST_CSR               0xE000E010u
#define SYST_RVR               0xE000E014u
#define SYST_CVR               0xE000E018u
#define SYST_CSR_ENABLE        (1u << 0)
#define SYST_CSR_TICKINT       (1u << 1)
#define SYST_CSR_CLKSOURCE     (1u << 2) /* 1 = processor clock */
#define SYST_CSR_COUNTFLAG     (1u << 16)
#define NVIC_ICER              0xE000E180u
#define NVIC_ICPR              0xE000E280u
#define SCB_ICSR               0xE000ED04u
#define SCB_VTOR               0xE000ED08u
#define SCB_SHPR3              0xE000ED20u

#endif /* RK3506_M0_H */
