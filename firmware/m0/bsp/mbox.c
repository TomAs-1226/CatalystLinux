/* SPDX-License-Identifier: Apache-2.0 */
/*
 * The M0 ("B") side of the two Rockchip mailboxes Linux's rpmsg transport
 * (drivers/rpmsg/rockchip_rpmsg_mbox.c) uses:
 *
 *   Linux -> M0  mailbox 3, A2B: cmd = link id, data = "RMSG" on every kick
 *                (the first one is the handshake); cmd 0 / data 0 on remove.
 *   M0 -> Linux  mailbox 0, B2A: "I put buffers in your RX ring"   (vq 0)
 *                mailbox 3, B2A: "I consumed buffers from your TX ring" (vq 1)
 *
 * Polled, not interrupt-driven: the idle hook checks A2B every pass and the
 * link thread at least every millisecond. That costs one bus read and means
 * no interrupt routing (INTMUX) has to be right for the link to work.
 */
#include "board.h"
#include "rk3506_m0.h"

int mbox_pending(void)
{
	return (int)(REG32(MBOX3_BASE + MBOX_A2B_STATUS) & 1u);
}

enum mbox_event mbox_poll(uint32_t *cmd, uint32_t *data)
{
	uint32_t c, d;

	if (!(REG32(MBOX3_BASE + MBOX_A2B_STATUS) & 1u))
		return MBOX_NONE;
	c = REG32(MBOX3_BASE + MBOX_A2B_CMD);
	d = REG32(MBOX3_BASE + MBOX_A2B_DATA);
	/* Acknowledge: Linux's last_tx_done() polls this bit before it sends again. */
	REG32(MBOX3_BASE + MBOX_A2B_STATUS) = 1u;
	if (cmd)
		*cmd = c;
	if (data)
		*data = d;
	if ((c & 0xFFu) == CATM0_RPMSG_LINK_ID && d == RPMSG_MBOX_MAGIC)
		return MBOX_KICK;
	if (c == 0 && d == 0)
		return MBOX_REMOVE;
	return MBOX_OTHER;
}

void mbox_notify(uint32_t queue)
{
	uint32_t base = (queue & 1u) ? MBOX3_BASE : MBOX0_BASE;

	/* Linux has not taken the previous one yet: it will see this update too.
	 * (Its IRQ handler clears the status bit before it scans the ring, so a
	 * set bit means the scan has not started.) */
	if (REG32(base + MBOX_B2A_STATUS) & 1u)
		return;
	/* Trigger on the CMD write (trigger mode 0), with DATA already in place.
	 * Should the mode bit not take, a DATA-triggered mailbox still delivers
	 * the right DATA (Linux checks only DATA; CMD is the link id, logged).
	 * Only the trigger bit is written (write-masked): the B2A interrupt
	 * enable (bit 0) belongs to Linux. */
	REG32(base + MBOX_B2A_INTEN) = HIWORD(MBOX_TRIGGER_MODE, 0);
	REG32(base + MBOX_B2A_DATA) = RPMSG_MBOX_MAGIC;
	REG32(base + MBOX_B2A_CMD) = CATM0_RPMSG_LINK_ID;
}
