/* SPDX-License-Identifier: Apache-2.0 */
/*
 * Catalyst Arc M0 board bring-up: status page, time base, SysTick, console.
 *
 * Linux (the catalyst-arc-m0 loader) has already enabled every clock the M0
 * needs, zeroed the status page and written the two rates it knows into it
 * (timer_hz, hclk_hz). This file touches no clock, reset or pin register.
 */
#include <rtthread.h>
#include <rthw.h>
#include "board.h"
#include "rk3506_m0.h"

#ifndef FW_VERSION
#define FW_VERSION 0x00010000u
#endif

#define DEFAULT_TIMER_HZ 24000000u
#define DEFAULT_CORE_HZ  200000000u

uint32_t tb_ticks_per_us = 24;
static uint32_t tb_down;       /* 1 if TIMER5 counts down */
static uint32_t tb_dead;       /* 1 if TIMER5 does not count: use the RTOS tick */
static uint32_t tb_last, tb_rem, tb_us;
static uint32_t systick_div;
static uint32_t nominal_state, stalled;

/* ---- status page and log --------------------------------------------------- */

/* The state the application is in; a watchdog stall is shown on top of it
 * and taken off again when the acquisition task recovers. */
void board_set_state(uint32_t state)
{
	rt_base_t level = rt_hw_interrupt_disable();

	nominal_state = state;
	if (!stalled && g_status->state != CATM0_ST_FAULT)
		g_status->state = state;
	rt_hw_interrupt_enable(level);
}

uint32_t board_state(void)
{
	return nominal_state;
}

void board_set_stalled(int on)
{
	rt_base_t level = rt_hw_interrupt_disable();

	stalled = (uint32_t)on;
	if (g_status->state != CATM0_ST_FAULT)
		g_status->state = on ? CATM0_ST_STALLED : nominal_state;
	rt_hw_interrupt_enable(level);
}

void board_systick_priority(void)
{
	/* SysTick above PendSV, so a context switch never delays a sample. */
	REG32(SCB_SHPR3) = 0x80000000u | (REG32(SCB_SHPR3) & 0x00FFFFFFu);
}

/* rt_kprintf() lands here: a byte ring Linux reads from the status page. */
void rt_hw_console_output(const char *str)
{
	uint32_t head = g_status->log_head;
	volatile char *log = g_status->log;

	while (*str) {
		log[head % CATM0_LOG_SIZE] = *str++;
		head++;
	}
	g_status->log_head = head;
}

/* ---- time base: TIMER0 channel 5 --------------------------------------------- */

static uint32_t timer_raw(void)
{
	return REG32(TIMER5_BASE + TIMER_CURRENT_VALUE0);
}

uint32_t tb_ticks(void)
{
	uint32_t v = timer_raw();

	return tb_down ? ~v : v;
}

uint32_t tb_now_us(void)
{
	rt_base_t level;
	uint32_t now, d, us;

	if (tb_dead)
		return (uint32_t)rt_tick_get() * 1000u;
	level = rt_hw_interrupt_disable();
	now = tb_ticks();
	d = now - tb_last + tb_rem;
	tb_last = now;
	tb_us += d / tb_ticks_per_us;
	tb_rem = d % tb_ticks_per_us;
	us = tb_us;
	rt_hw_interrupt_enable(level);
	return us;
}

static void timebase_init(void)
{
	uint32_t hz = g_status->timer_hz;
	uint32_t a, b, i;

	if (hz == 0)
		hz = DEFAULT_TIMER_HZ;
	if (hz % 1000000u != 0 || hz < 1000000u) {
		rt_kprintf("timer5: %u Hz is not a whole number of MHz, assuming 24 MHz\n", hz);
		hz = DEFAULT_TIMER_HZ;
	}
	tb_ticks_per_us = hz / 1000000u;

	/* Free-running 64-bit counter over the full range. Linux does not use
	 * this channel (its clock source is the ARM arch timer). */
	REG32(TIMER5_BASE + TIMER_CONTROLREG) = 0;
	REG32(TIMER5_BASE + TIMER_LOAD_COUNT0) = 0xFFFFFFFFu;
	REG32(TIMER5_BASE + TIMER_LOAD_COUNT1) = 0xFFFFFFFFu;
	REG32(TIMER5_BASE + TIMER_INTSTATUS) = 1;
	REG32(TIMER5_BASE + TIMER_CONTROLREG) = TIMER_CTRL_ENABLE;

	/* Which way does it count, and does it count at all? */
	a = timer_raw();
	for (i = 0; i < 2000u; i++)
		__asm volatile ("nop");
	b = timer_raw();
	if (a == b) {
		tb_dead = 1;
		rt_kprintf("timer5: not counting (clock off?), timestamps fall back to 1 ms resolution\n");
	} else {
		tb_down = (uint32_t)(a - b) < 0x80000000u;
	}
	tb_last = tb_ticks();
	g_status->timer_hz = hz;
}

/* ---- SysTick: RTOS tick and encoder sampling --------------------------------- */

static uint32_t measure_core_hz(void)
{
	uint32_t t0, s0, s1, window = tb_ticks_per_us * 20000u; /* 20 ms */

	REG32(SYST_CSR) = 0;
	REG32(SYST_RVR) = 0x00FFFFFFu;
	REG32(SYST_CVR) = 0;
	REG32(SYST_CSR) = SYST_CSR_CLKSOURCE | SYST_CSR_ENABLE;
	t0 = tb_ticks();
	while (tb_ticks() == t0)
		;
	t0 = tb_ticks();
	s0 = REG32(SYST_CVR);
	while ((uint32_t)(tb_ticks() - t0) < window)
		;
	s1 = REG32(SYST_CVR);
	REG32(SYST_CSR) = 0;
	return ((s0 - s1) & 0x00FFFFFFu) * 50u;
}

static void systick_init(void)
{
	uint32_t hint = g_status->hclk_hz, hz;

	if (!tb_dead) {
		hz = measure_core_hz();
		if (hint && (hz > hint + hint / 20u || hz + hint / 20u < hint))
			rt_kprintf("core clock: measured %u Hz, Linux says %u Hz; using the measurement\n",
				   hz, hint);
	} else {
		hz = hint ? hint : DEFAULT_CORE_HZ;
	}
	g_status->core_hz = hz;
	g_status->tick_src = CATM0_TICK_SYSTICK;

	/* RT-Thread's first context switch rewrites SHPR3 (PendSV and SysTick
	 * both lowest); the acquisition task sets SysTick back above PendSV. */
	board_systick_priority();
	REG32(SYST_RVR) = hz / BOARD_SAMPLE_HZ - 1u;
	REG32(SYST_CVR) = 0;
	REG32(SYST_CSR) = SYST_CSR_CLKSOURCE | SYST_CSR_TICKINT | SYST_CSR_ENABLE;
}

void SysTick_Handler(void)
{
	rt_interrupt_enter();
	app_fast_sample();
	if (++systick_div >= BOARD_SAMPLE_DIV) {
		systick_div = 0;
		rt_tick_increase();
		app_tick_check();
	}
	rt_interrupt_leave();
}

/* ---- RT-Thread hooks --------------------------------------------------------- */

void rt_hw_board_init(void)
{
	uint32_t i;

	/* Nothing in the NVIC is ours; make sure nothing is left enabled. */
	REG32(NVIC_ICER) = 0xFFFFFFFFu;
	REG32(NVIC_ICPR) = 0xFFFFFFFFu;

	g_status->abi = CATM0_ABI_VERSION;
	g_status->fw_version = FW_VERSION;
	nominal_state = CATM0_ST_BOOT;
	g_status->state = CATM0_ST_BOOT;
	for (i = 0; i < 6; i++)
		g_status->reserved1[i] = 0;
	g_status->magic = CATM0_STATUS_MAGIC;

	timebase_init();
	systick_init();
	rt_kprintf("catalyst-arc-m0 %u.%u.%u: core %u Hz, timer %u Hz%s\n",
		   (FW_VERSION >> 16) & 0xFFu, (FW_VERSION >> 8) & 0xFFu, FW_VERSION & 0xFFu,
		   g_status->core_hz, g_status->timer_hz, tb_dead ? " (dead)" : "");
}

void rt_application_init(void); /* app/main.c */

/* RT-Thread's components.c is not built; this is its startup sequence for a
 * single-core kernel without heap, timer thread or components. */
int rtthread_startup(void)
{
	rt_hw_interrupt_disable();
	rt_hw_board_init();
	rt_system_timer_init();
	rt_system_scheduler_init();
	rt_application_init();
	rt_thread_idle_init();
	rt_thread_defunct_init();
	rt_system_scheduler_start();
	return 0;
}
