/* SPDX-License-Identifier: Apache-2.0 */
/*
 * Catalyst Arc M0: the rpmsg link to Linux.
 *
 * One thread owns rpmsg-lite and the mailboxes; nothing else calls into
 * them, so rpmsg-lite's bare-metal environment (no locks) is safe. The
 * thread wakes when the idle hook sees a mailbox message and in any case
 * every millisecond, then:
 *
 *   1. takes mailbox messages: the first kick after boot (or after Linux
 *      removed its rpmsg device) is the handshake and brings rpmsg-lite up,
 *      then the endpoint "rpmsg-raw" is announced so Linux's rpmsg_char
 *      makes a /dev/rpmsgN for it;
 *   2. polls the receive ring (also without a kick: Linux skips kicks while
 *      its last one is still pending) and handles the frames;
 *   3. sends queued frames while rpmsg has free buffers.
 *
 * Nothing goes to the A7 before it has sent a frame (that is how the M0
 * learns its address), and nothing is produced while the A7 has been silent
 * for LINK_A7_SILENCE_MS: an A7 that stops reading must not make Linux queue
 * our messages without limit. Any frame from the A7 resumes the stream.
 */
#include <rtthread.h>
#include <rthw.h>
#include "rpmsg_lite.h"
#include "rpmsg_ns.h"
#include "board.h"
#include "app.h"

#define INBOX_LEN      8u
#define INBOX_FRAME    32u /* the longest A7 -> M0 frame is 22 bytes */
#define BAD_REPORTS_PER_SECOND 10u

#define TVQ_ID RL_GET_VQ_ID(CATM0_RPMSG_LINK_ID, 0u)
#define RVQ_ID RL_GET_VQ_ID(CATM0_RPMSG_LINK_ID, 1u)

static struct rt_semaphore link_sem;
static struct rpmsg_lite_instance rl_ctx;
static struct rpmsg_lite_ept_static_context ept_ctx;
static struct rpmsg_lite_instance *rl;
static struct rpmsg_lite_endpoint *ept;
static int announced;
static uint32_t a7_addr;           /* 0 until the A7 speaks */
static rt_tick_t a7_last_rx;
static uint16_t tx_seq;
static volatile int streaming;

/* Frames copied out of the rpmsg receive callback, handled after it returns. */
static struct {
	uint8_t len;
	uint8_t buf[INBOX_FRAME];
	uint32_t src;
} inbox[INBOX_LEN];
static uint32_t inbox_n;

/* Outgoing queue: many producers (acquisition task, link thread), one consumer. */
static struct {
	uint8_t type, len;
	uint8_t payload[TXQ_MAX_PAYLD];
} txq[TXQ_LEN];
static uint32_t txq_head, txq_tail; /* free-running; head - tail = queued */

static uint32_t bad_this_second, bad_second_start;

/* ---- queue --------------------------------------------------------------------- */

int txq_push(uint8_t type, const uint8_t *payload, uint8_t len)
{
	rt_base_t level;
	uint32_t i;

	if (len > TXQ_MAX_PAYLD)
		return 0;
	level = rt_hw_interrupt_disable();
	if (txq_head - txq_tail >= TXQ_LEN) {
		g_status->tx_dropped = g_status->tx_dropped + 1;
		rt_hw_interrupt_enable(level);
		return 0;
	}
	i = txq_head % TXQ_LEN;
	txq[i].type = type;
	txq[i].len = len;
	for (uint32_t k = 0; k < len; k++)
		txq[i].payload[k] = payload[k];
	txq_head++;
	rt_hw_interrupt_enable(level);
	return 1;
}

static void txq_clear(void)
{
	rt_base_t level = rt_hw_interrupt_disable();

	txq_tail = txq_head;
	rt_hw_interrupt_enable(level);
}

/* ---- sending ------------------------------------------------------------------- */

/* Encode with the next seq and hand to rpmsg. 1 = sent, 0 = no buffer. */
static int send_now(uint8_t type, const uint8_t *payload, uint8_t len)
{
	uint8_t frame[M0P_HEADER_LEN + M0P_LEN_IMU_SAMPLE];
	uint8_t p[M0P_LEN_IMU_SAMPLE];
	size_t n;
	int32_t rc;

	if (!rl || !ept || !announced || !a7_addr)
		return 0;
	for (uint8_t i = 0; i < len && i < sizeof p; i++)
		p[i] = payload[i];
	/* TIME_SYNC_RESP carries the M0 time at the moment it leaves. */
	if (type == M0P_TIME_SYNC_RESP && len == M0P_LEN_TIME_SYNC_RESP) {
		uint32_t now = tb_now_us();

		p[0] = (uint8_t)now;
		p[1] = (uint8_t)(now >> 8);
		p[2] = (uint8_t)(now >> 16);
		p[3] = (uint8_t)(now >> 24);
	}
	n = m0p_encode(frame, sizeof frame, type, tx_seq, p, len);
	if (n == 0)
		return 1; /* cannot happen for our own types; drop rather than retry forever */
	rc = rpmsg_lite_send(rl, ept, a7_addr, (char *)frame, (uint32_t)n, RL_DONT_BLOCK);
	if (rc != RL_SUCCESS)
		return 0;
	tx_seq++;
	g_status->tx_frames = g_status->tx_frames + 1;
	return 1;
}

static void drain(void);

/* Replies from the command handler: straight out, or queued if rpmsg is full.
 * Frames already queued go first, so seq numbers stay in order. */
static void reply(uint8_t type, const uint8_t *payload, uint8_t len)
{
	drain();
	if (txq_head == txq_tail && send_now(type, payload, len))
		return;
	if (type == M0P_TIME_SYNC_RESP)
		return; /* a late time-sync answer is worse than none: the A7 retries */
	txq_push(type, payload, len);
}

static void drain(void)
{
	while (txq_tail != txq_head) {
		uint32_t i = txq_tail % TXQ_LEN;

		if (!send_now(txq[i].type, txq[i].payload, txq[i].len))
			return;
		txq_tail++;
	}
}

/* ---- receiving ------------------------------------------------------------------ */

static int32_t rx_cb(void *payload, uint32_t len, uint32_t src, void *priv)
{
	(void)priv;
	if (inbox_n >= INBOX_LEN || len > INBOX_FRAME) {
		g_status->rx_bad = g_status->rx_bad + 1;
		return RL_RELEASE;
	}
	inbox[inbox_n].len = (uint8_t)len;
	inbox[inbox_n].src = src;
	for (uint32_t i = 0; i < len; i++)
		inbox[inbox_n].buf[i] = ((const uint8_t *)payload)[i];
	inbox_n++;
	return RL_RELEASE;
}

static void report_bad(int err)
{
	struct m0p_error e;
	uint8_t buf[M0P_LEN_ERROR];
	rt_tick_t now = rt_tick_get();

	if (now - bad_second_start >= RT_TICK_PER_SECOND) {
		bad_second_start = now;
		bad_this_second = 0;
	}
	if (++bad_this_second > BAD_REPORTS_PER_SECOND)
		return;
	e.t_m0_us = tb_now_us();
	e.code = ERR_OTHER;
	e.sub = SUB_RPMSG;
	e.detail = (uint16_t)(-err); /* 1 truncated .. 7 payload length, as enum m0p_err */
	m0p_pack_error(buf, &e);
	reply(M0P_ERROR, buf, sizeof buf);
}

static void handle_inbox(void)
{
	for (uint32_t k = 0; k < inbox_n; k++) {
		struct m0p_frame f;
		int rc = m0p_decode(inbox[k].buf, inbox[k].len, &f);

		/* Whatever arrives proves the A7 is there and tells us its address. */
		a7_addr = inbox[k].src;
		g_status->a7_addr = a7_addr;
		a7_last_rx = rt_tick_get();
		if (rc != M0P_OK) {
			g_status->rx_bad = g_status->rx_bad + 1;
			report_bad(rc);
			continue;
		}
		g_status->rx_frames = g_status->rx_frames + 1;
		app_handle_frame(&f, reply);
	}
	inbox_n = 0;
}

/* ---- link up / down -------------------------------------------------------------- */

static void link_down(const char *why)
{
	if (rl) {
		if (ept)
			rpmsg_lite_destroy_ept(rl, ept);
		rpmsg_lite_deinit(rl);
	}
	rl = RT_NULL;
	ept = RT_NULL;
	announced = 0;
	a7_addr = 0;
	g_status->a7_addr = 0;
	streaming = 0;
	inbox_n = 0;
	txq_clear();
	app_link_down();
	board_set_state(CATM0_ST_WAIT_LINK);
	rt_kprintf("link down: %s\n", why);
}

static void link_up(void)
{
	rl = rpmsg_lite_remote_init((void *)CATM0_SHMEM_PHYS, CATM0_RPMSG_LINK_ID,
				    RL_NO_FLAGS, &rl_ctx);
	if (!rl) {
		rt_kprintf("rpmsg-lite: remote init failed\n");
		return;
	}
	tx_seq = 0;
	g_status->link_ups = g_status->link_ups + 1;
	rt_kprintf("rpmsg: handshake from Linux, vrings at 0x%08x\n", CATM0_SHMEM_PHYS);
}

/* After link-up, create the endpoint and announce it once rpmsg-lite says
 * the link is up (the handshake kick on the TX ring does that). */
static void try_announce(void)
{
	if (!rl || announced || !rpmsg_lite_is_link_up(rl))
		return;
	if (!ept)
		ept = rpmsg_lite_create_ept(rl, CATM0_RPMSG_EPT_ADDR, rx_cb, RT_NULL, &ept_ctx);
	if (!ept)
		return;
	if (rpmsg_ns_announce(rl, ept, CATM0_RPMSG_NAME, (uint32_t)RL_NS_CREATE) == RL_SUCCESS) {
		announced = 1;
		board_set_state(CATM0_ST_LINKED);
		rt_kprintf("rpmsg: announced \"%s\" at address %u\n", CATM0_RPMSG_NAME,
			   CATM0_RPMSG_EPT_ADDR);
	}
}

static void take_mailbox(void)
{
	uint32_t cmd, data;
	enum mbox_event ev;

	while ((ev = mbox_poll(&cmd, &data)) != MBOX_NONE) {
		switch (ev) {
		case MBOX_KICK:
			if (!rl)
				link_up();
			/* Both rings may have news; the TX-ring kick is what marks
			 * the link up in rpmsg-lite. */
			if (rl) {
				env_isr(TVQ_ID);
				env_isr(RVQ_ID);
			}
			break;
		case MBOX_REMOVE:
			if (rl)
				link_down("Linux removed its rpmsg device");
			break;
		default:
			rt_kprintf("mailbox: unexpected cmd 0x%08x data 0x%08x\n", cmd, data);
			break;
		}
	}
}

/* ---- the thread ------------------------------------------------------------------ */

int link_streaming(void)
{
	return streaming;
}

void link_wake(void)
{
	/* One pending wake is enough. */
	if (link_sem.value == 0)
		rt_sem_release(&link_sem);
}

void link_thread_entry(void *arg)
{
	(void)arg;
	board_set_state(CATM0_ST_WAIT_LINK);
	for (;;) {
		uint16_t detail;

		rt_sem_take(&link_sem, 1);
		take_mailbox();
		if (rl) {
			try_announce();
			env_isr(RVQ_ID); /* poll the receive ring even without a kick */
			handle_inbox();
		}

		streaming = rl && announced && a7_addr &&
			    rt_tick_get() - a7_last_rx < LINK_A7_SILENCE_MS;
		if (!streaming && txq_head != txq_tail)
			txq_clear(); /* nobody is listening; do not send stale data later */

		/* Also while the link is down, so a stall is always acknowledged. */
		if (app_take_watchdog_report(&detail)) {
			struct m0p_error e = { .t_m0_us = tb_now_us(), .code = ERR_WATCHDOG,
					       .sub = SUB_GENERIC, .detail = detail };
			uint8_t buf[M0P_LEN_ERROR];

			m0p_pack_error(buf, &e);
			if (streaming)
				reply(M0P_ERROR, buf, sizeof buf);
			rt_kprintf("watchdog: acquisition silent for %u ms\n", detail);
		}
		if (streaming)
			drain();
	}
}

/* From rt_application_init(), before the scheduler starts. */
void link_init(void)
{
	rt_sem_init(&link_sem, "link", 0, RT_IPC_FLAG_PRIO);
}
