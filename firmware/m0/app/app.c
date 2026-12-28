/* SPDX-License-Identifier: Apache-2.0 */
/*
 * Catalyst Arc M0 application: the 1 kHz acquisition task, the encoders, the
 * commands from the A7, telemetry and the software watchdog.
 *
 * Phase 1 scope (docs/m0-realtime-design.md 1.1): no IMU (Linux's st_lsm6dsx
 * owns SPI1), no CAN. The M0 counts up to four quadrature encoders on the
 * DI1..DI8 ports (read-only GPIO0 reads, so Linux keeps the pins), stamps
 * everything with a microsecond clock, and reports health.
 */
#include <rtthread.h>
#include <rthw.h>
#include "board.h"
#include "rk3506_m0.h"
#include "app.h"
#include "enc.h"

#define ACQ_PRIO   2
#define LINK_PRIO  3
#define ACQ_STACK  768
#define LINK_STACK 1280

#define NUM_ENC              4u
#define ENC_KEEPALIVE_MS     100u /* report an idle encoder at least this often */
#define STALL_MS             100u /* acquisition silent this long = watchdog trip */
#define LATE_US              500u /* a 1 kHz cycle starting this late counts as late */
#define TELEMETRY_HZ_DEFAULT 10u
#define TEMP_NOT_MEASURED    (-32768) /* the M0 has no temperature sensor it can read */

/* DI ports -> GPIO0 bits (DTS gpio-line-names): DIn A/B pairs.
 * encoder 0 = DI1 (A, GPIO0_C5) / DI2 (B, C4), 1 = DI3/DI4 (C3/C2),
 * 2 = DI5/DI6 (C1/C0), 3 = DI7/DI8 (B7/B6). */
static const uint8_t enc_pin_a[NUM_ENC] = { 21, 19, 17, 15 };
static const uint8_t enc_pin_b[NUM_ENC] = { 20, 18, 16, 14 };

static struct enc enc[NUM_ENC];
static volatile uint8_t enc_enabled;      /* mask the sampler decodes */
static uint8_t enc_mode = 2;              /* 0 x1, 1 x2, 2 x4 */
static int32_t enc_base[NUM_ENC];         /* x4 count at START_ACQ */
static int32_t enc_last_pos[NUM_ENC];     /* last reported position (scaled) */
static uint32_t enc_last_report[NUM_ENC]; /* tick of the last report */

static struct m0p_config cfg = {
	.imu_odr = 7, .fs_accel = 2, .fs_gyro = 3, .imu_lpf = 0,
	.enc_mask = 0x0F, .telemetry_hz = TELEMETRY_HZ_DEFAULT,
};
static volatile uint8_t acquiring;

static struct rt_thread acq_thread, link_thread;
static uint8_t acq_stack[ACQ_STACK] __attribute__((aligned(8)));
static uint8_t link_stack[LINK_STACK] __attribute__((aligned(8)));

/* Watchdog bookkeeping (written by the acquisition task, read in SysTick). */
static volatile rt_tick_t acq_beat_tick;
static volatile uint8_t wd_tripped, wd_reported;
static volatile uint16_t wd_detail;

/* CPU load: idle time measured by the idle hook in timer ticks. */
static uint32_t idle_last_t, idle_acc;
static uint8_t cpu_load_pct;
static uint16_t enc_hz_now;
static uint32_t enc_frames_this_second;

/* ---- encoder sampling ----------------------------------------------------- */

static uint8_t enc_ab(uint32_t port, uint32_t i)
{
	return (uint8_t)(((port >> enc_pin_a[i]) & 1u) | (((port >> enc_pin_b[i]) & 1u) << 1));
}

/* SysTick (20 kHz) and the idle loop. Interrupts are off in both. */
void app_fast_sample(void)
{
	uint32_t port, t = 0, i, mask = enc_enabled;
	int have_t = 0;

	if (!mask)
		return;
	port = REG32(GPIO0_BASE + GPIO_EXT_PORT);
	for (i = 0; i < NUM_ENC; i++) {
		uint8_t ab;

		if (!(mask & (1u << i)))
			continue;
		ab = enc_ab(port, i);
		if (ab == enc[i].ab)
			continue;
		if (!have_t) {
			t = tb_ticks();
			have_t = 1;
		}
		enc_edge(&enc[i], ab, t);
	}
}

static void enc_apply_mask(uint8_t mask)
{
	rt_base_t level = rt_hw_interrupt_disable();
	uint32_t port = REG32(GPIO0_BASE + GPIO_EXT_PORT), i;

	for (i = 0; i < NUM_ENC; i++) {
		if ((mask & (1u << i)) && !(enc_enabled & (1u << i))) {
			enc_reset(&enc[i], enc_ab(port, i));
			enc_base[i] = 0;
			enc_last_pos[i] = 0;
		}
	}
	enc_enabled = mask;
	rt_hw_interrupt_enable(level);
}

static uint32_t illegal_total(void)
{
	uint32_t i, n = 0;

	for (i = 0; i < NUM_ENC; i++)
		n += enc[i].illegal;
	return n;
}

/* ---- the 1 kHz task --------------------------------------------------------- */

static void report_encoders(uint32_t now_us, rt_tick_t tick)
{
	uint32_t i;

	for (i = 0; i < NUM_ENC; i++) {
		struct m0p_encoder_tick et;
		uint8_t buf[M0P_LEN_ENCODER_TICK];
		struct enc snap;
		rt_base_t level;
		uint32_t now_t;
		int32_t pos;

		if (!(enc_enabled & (1u << i)))
			continue;
		level = rt_hw_interrupt_disable();
		snap = enc[i];
		now_t = tb_ticks();
		rt_hw_interrupt_enable(level);

		pos = enc_scaled(snap.count - enc_base[i], enc_mode);
		if (pos == enc_last_pos[i] && tick - enc_last_report[i] < ENC_KEEPALIVE_MS)
			continue;
		et.t_m0_us = now_us;
		et.encoder_id = (uint8_t)i;
		et.flags = snap.dir > 0 ? 1u : 0u;
		et.delta = pos - enc_last_pos[i];
		et.position = pos;
		et.period_us = enc_period_us(&snap, now_t, tb_ticks_per_us);
		m0p_pack_encoder_tick(buf, &et);
		if (txq_push(M0P_ENCODER_TICK, buf, sizeof buf)) {
			enc_last_pos[i] = pos;
			enc_last_report[i] = tick;
			enc_frames_this_second++;
		}
	}
}

void app_telemetry(uint8_t out[M0P_LEN_TELEMETRY])
{
	struct m0p_telemetry t;
	uint32_t st = board_state();

	t.t_m0_us = tb_now_us();
	t.state = (g_status->state == CATM0_ST_STALLED || st == CATM0_ST_FAULT) ? 2u : (acquiring ? 1u : 0u);
	t.imu_hz = 0; /* phase 1: the IMU is read by Linux */
	t.enc_hz = (uint8_t)(enc_hz_now > 255u ? 255u : enc_hz_now);
	t.cpu_load_pct = cpu_load_pct;
	t.dropped = (uint16_t)g_status->tx_dropped;
	t.overrun = (uint16_t)illegal_total();
	t.temp_m0_c = TEMP_NOT_MEASURED;
	m0p_pack_telemetry(out, &t);
}

static void acq_thread_entry(void *arg)
{
	rt_tick_t wake = rt_tick_get(), tel_next = wake;
	uint32_t expect_us = tb_now_us(), second_t0 = tb_ticks();
	uint32_t ms_in_second = 0;

	(void)arg;
	board_systick_priority();
	for (;;) {
		uint32_t start_us, end_us, late;
		rt_tick_t tick;

		rt_thread_delay_until(&wake, 1);
		tick = rt_tick_get();
		start_us = tb_now_us();
		acq_beat_tick = tick;
		expect_us += 1000u;
		late = start_us - expect_us;
		if ((int32_t)late > (int32_t)LATE_US) {
			g_status->late_cycles = g_status->late_cycles + 1;
			expect_us = start_us; /* re-anchor after a hiccup */
		} else if ((int32_t)late < -(int32_t)LATE_US) {
			expect_us = start_us;
		} else {
			/* Follow the slow drift between SysTick (the core clock) and
			 * the 24 MHz timer, so only real hiccups count as late. */
			expect_us += (uint32_t)((int32_t)late / 64);
		}

		if (acquiring && link_streaming())
			report_encoders(start_us, tick);

		if (cfg.telemetry_hz && link_streaming() && (rt_int32_t)(tick - tel_next) >= 0) {
			uint8_t buf[M0P_LEN_TELEMETRY];

			app_telemetry(buf);
			txq_push(M0P_TELEMETRY, buf, sizeof buf);
			tel_next = tick + RT_TICK_PER_SECOND / cfg.telemetry_hz;
		}

		/* Once a second: CPU load and the encoder report rate. */
		if (++ms_in_second >= 1000u) {
			uint32_t now = tb_ticks(), span = now - second_t0, idle;
			uint32_t n = 0, i;
			rt_base_t level = rt_hw_interrupt_disable();

			idle = idle_acc;
			idle_acc = 0;
			rt_hw_interrupt_enable(level);
			second_t0 = now;
			ms_in_second = 0;
			if (span)
				cpu_load_pct = (uint8_t)(idle >= span ? 0u : 100u - (uint32_t)(((uint64_t)idle * 100u) / span));
			for (i = 0; i < NUM_ENC; i++)
				n += (enc_enabled >> i) & 1u;
			enc_hz_now = (uint16_t)(n ? enc_frames_this_second / n : 0u);
			enc_frames_this_second = 0;
			g_status->cpu_load_pct = cpu_load_pct;
		}

		g_status->heartbeat = g_status->heartbeat + 1;
		g_status->uptime_ms = tick;
		g_status->enc_illegal = illegal_total();
		end_us = tb_now_us();
		if (end_us - start_us > g_status->cycle_max_us)
			g_status->cycle_max_us = end_us - start_us;
	}
}

/* ---- idle hook and software watchdog ------------------------------------------ */

static void idle_hook(void)
{
	rt_base_t level = rt_hw_interrupt_disable();
	uint32_t t = tb_ticks(), gap = t - idle_last_t;

	app_fast_sample();
	/* Gaps shorter than 50 us are this loop going round (with maybe a
	 * SysTick in between); longer ones mean a thread ran. */
	if (gap < 50u * tb_ticks_per_us)
		idle_acc += gap;
	idle_last_t = t;
	rt_hw_interrupt_enable(level);

	if (mbox_pending())
		link_wake();
}

/* SysTick, once per 1 ms tick. The acquisition task beats every millisecond;
 * if it misses STALL_MS of them the M0 is overloaded or wedged: mark the
 * status page (Linux can see that without rpmsg) and have the link thread
 * send ERROR 0x06. Recovery clears the state again. */
void app_tick_check(void)
{
	rt_tick_t now = rt_tick_get(), silent;

	if (acq_beat_tick == 0)
		return; /* not started yet */
	silent = now - acq_beat_tick;
	if (silent > STALL_MS) {
		if (!wd_tripped) {
			wd_tripped = 1;
			wd_reported = 0;
			wd_detail = (uint16_t)(silent > 0xFFFFu ? 0xFFFFu : silent);
			board_set_stalled(1);
		}
	} else if (wd_tripped && wd_reported) {
		wd_tripped = 0;
		board_set_stalled(0);
	}
}

/* Link thread: one report per trip. */
int app_take_watchdog_report(uint16_t *detail)
{
	if (!wd_tripped || wd_reported)
		return 0;
	*detail = wd_detail;
	wd_reported = 1;
	return 1;
}

/* ---- commands ------------------------------------------------------------------ */

static void ack(reply_fn reply, const struct m0p_frame *f, uint8_t status)
{
	struct m0p_ack a = { .acked_type = f->type, .status = status, .seq_echo = f->seq };
	uint8_t buf[M0P_LEN_ACK];

	m0p_pack_ack(buf, &a);
	reply(M0P_ACK_M0, buf, sizeof buf);
}

static void error(reply_fn reply, uint8_t code, uint8_t sub, uint16_t detail)
{
	struct m0p_error e = { .t_m0_us = tb_now_us(), .code = code, .sub = sub, .detail = detail };
	uint8_t buf[M0P_LEN_ERROR];

	m0p_pack_error(buf, &e);
	reply(M0P_ERROR, buf, sizeof buf);
}

static void start_acq(const struct m0p_frame *f, reply_fn reply)
{
	struct m0p_start_acq s;
	uint8_t status = ACK_OK, i;
	int want_imu;

	m0p_unpack_start_acq(f->payload, &s);
	if (s.enc_mode > 2) {
		ack(reply, f, ACK_BAD_PAYLOAD);
		return;
	}
	/* bit0 IMU: phase 1 leaves the IMU to Linux; imu_hz 0xFF means "no IMU"
	 * anyway. bit2 CAN and anything above: not here. */
	want_imu = (s.sources & 0x01u) && s.imu_hz != 0xFFu;
	if (want_imu || (s.sources & ~0x03u))
		status = ACK_UNSUPPORTED;

	enc_mode = s.enc_mode;
	if (s.sources & 0x02u) {
		rt_base_t level;

		enc_apply_mask(cfg.enc_mask & 0x0Fu);
		level = rt_hw_interrupt_disable();
		for (i = 0; i < NUM_ENC; i++) {
			enc_base[i] = enc[i].count;
			enc_last_pos[i] = 0;
			enc_last_report[i] = 0;
		}
		rt_hw_interrupt_enable(level);
		acquiring = 1;
		board_set_state(CATM0_ST_ACQUIRING);
	} else if (status == ACK_OK) {
		/* Nothing this firmware can acquire was asked for. */
		status = ACK_UNSUPPORTED;
	}
	ack(reply, f, status);
}

static void config(const struct m0p_frame *f, reply_fn reply)
{
	struct m0p_config c;

	m0p_unpack_config(f->payload, &c);
	if (c.imu_odr > 9 || c.fs_accel > 3 || c.fs_gyro > 4 || c.enc_mask > 0x0F) {
		ack(reply, f, ACK_BAD_PAYLOAD);
		error(reply, ERR_BAD_CONFIG, SUB_GENERIC, (uint16_t)(c.enc_mask > 0x0F ? 4u :
		      c.fs_gyro > 4 ? 2u : c.fs_accel > 3 ? 1u : 0u));
		return;
	}
	cfg = c;
	/* A running acquisition picks up a new mask at once. */
	if (acquiring)
		enc_apply_mask(cfg.enc_mask);
	ack(reply, f, ACK_OK);
}

void app_handle_frame(const struct m0p_frame *f, reply_fn reply)
{
	switch (f->type) {
	case M0P_START_ACQ:
		start_acq(f, reply);
		break;
	case M0P_STOP:
		acquiring = 0;
		if (board_state() == CATM0_ST_ACQUIRING)
			board_set_state(CATM0_ST_LINKED);
		ack(reply, f, ACK_OK);
		break;
	case M0P_CONFIG:
		config(f, reply);
		break;
	case M0P_TIME_SYNC: {
		struct m0p_time_sync ts;
		struct m0p_time_sync_resp r;
		uint8_t buf[M0P_LEN_TIME_SYNC_RESP];

		m0p_unpack_time_sync(f->payload, &ts);
		r.t_a7_echo = ts.t_a7_ns;
		r.t_m0_us = 0; /* stamped by the link thread right before it sends */
		m0p_pack_time_sync_resp(buf, &r);
		reply(M0P_TIME_SYNC_RESP, buf, sizeof buf);
		break;
	}
	case M0P_PING: {
		uint8_t buf[M0P_LEN_TELEMETRY];

		app_telemetry(buf);
		reply(M0P_TELEMETRY, buf, sizeof buf);
		break;
	}
	case M0P_ACK:
		break; /* the A7 acknowledging something: nothing to do */
	default:
		/* An M0 -> A7 type sent to us. */
		error(reply, ERR_OTHER, SUB_RPMSG, f->type);
		break;
	}
}

/* Called when the link goes down: stop producing. */
void app_link_down(void)
{
	acquiring = 0;
}

/* ---- startup ------------------------------------------------------------------- */

void rt_application_init(void)
{
	enc_apply_mask(0);
	link_init();
	idle_last_t = tb_ticks();
	rt_thread_idle_sethook(idle_hook);

	rt_thread_init(&acq_thread, "acq", acq_thread_entry, RT_NULL,
		       acq_stack, sizeof acq_stack, ACQ_PRIO, 1);
	rt_thread_init(&link_thread, "link", link_thread_entry, RT_NULL,
		       link_stack, sizeof link_stack, LINK_PRIO, 1);
	rt_thread_startup(&acq_thread);
	rt_thread_startup(&link_thread);
}
