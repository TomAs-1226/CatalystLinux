/* SPDX-License-Identifier: (GPL-2.0-only OR MIT) */
/*
 * Catalyst Arc: what the Cortex-M0 firmware and the Linux side (the
 * catalyst-arc-m0 kernel module, m0ctl) agree on, apart from the rpmsg
 * message protocol itself (that is app/proto.h and docs/m0-realtime-design.md).
 *
 * Shared by GPL kernel code and the firmware, hence the dual licence. Every
 * field is little-endian, 32-bit aligned; both cores are little-endian.
 *
 * Addresses (verified against Rockchip's own U-Boot and kernel, see
 * firmware/m0/README.md, "Memory map"):
 *
 *   0xfff80000..0xfff8bfff  48 KiB on-chip SRAM. The M0 does NOT run from its
 *                           start: Rockchip's U-Boot hands the M0
 *                           0xfff84000 (32 KiB) as its code/data TCM.
 *   0xfff84000              the M0 image, linked at 0x00000000: an OP-TEE
 *                           call (SIP_MCU_CFG, CODE_START_ADDR) maps the M0's
 *                           address 0 onto this SRAM before it is released.
 *   0x07c00000              rpmsg vrings (64 KiB for the one vdev), Linux
 *                           master, M0 remote; link-id 0x03.
 *   0x07c10000              the status page below (4 KiB, still inside the
 *                           128 KiB no-map rpmsg carve-out of the DT).
 */
#ifndef CATALYST_M0_ABI_H
#define CATALYST_M0_ABI_H

#ifdef __KERNEL__
#include <linux/types.h>
typedef u32 catm0_u32;
#else
#include <stdint.h>
typedef uint32_t catm0_u32;
#endif

/* ---- memory map ------------------------------------------------------- */
#define CATM0_TCM_PHYS        0xfff84000u /* where the A7 copies the image */
#define CATM0_TCM_SIZE        0x00008000u /* 32 KiB: code + data + stacks  */
#define CATM0_SHMEM_PHYS      0x07c00000u /* rpmsg vrings (DT rpmsg@7c00000) */
#define CATM0_STATUS_PHYS     0x07c10000u /* the status page below          */
#define CATM0_STATUS_SIZE     0x00001000u
#define CATM0_RPMSG_LINK_ID   0x03u       /* DT rockchip,link-id            */
#define CATM0_RPMSG_EPT_ADDR  30u         /* the M0's endpoint address      */
#define CATM0_RPMSG_NAME      "rpmsg-raw" /* rpmsg_char binds to this name  */

/* ---- the image ---------------------------------------------------------
 *
 * The image is always exactly CATM0_TCM_SIZE bytes (padded with 0xff), so
 * the loader copies a fixed size. Right after the 48-word vector table sits
 * this record; tools/mkimage.py fills in image_size and crc32 after linking.
 * crc32 is the IEEE CRC-32 (zlib's crc32(), Linux's crc32_le(~0, ..) ^ ~0)
 * of the whole image with the crc32 field itself taken as zero.
 */
#define CATM0_IMAGE_INFO_OFFSET 0xC0u
#define CATM0_IMAGE_MAGIC       0x304d5443u /* "CTM0" read as a LE word */
#define CATM0_ABI_VERSION       1u

struct catm0_image_info {
	catm0_u32 magic;        /* CATM0_IMAGE_MAGIC */
	catm0_u32 abi;          /* CATM0_ABI_VERSION */
	catm0_u32 fw_version;   /* 0x00MMmmpp */
	catm0_u32 image_size;   /* == CATM0_TCM_SIZE */
	catm0_u32 crc32;
	catm0_u32 status_phys;  /* CATM0_STATUS_PHYS, so the loader can check */
	catm0_u32 shmem_phys;   /* CATM0_SHMEM_PHYS */
	catm0_u32 link_id;      /* CATM0_RPMSG_LINK_ID */
	char build_id[32];      /* "catalyst-arc-m0 1.0.0 <git>" NUL-padded */
};

/* ---- the status page ---------------------------------------------------
 *
 * The M0 writes it, Linux only reads it, except for the two fields marked
 * IN: the loader zeroes the page, writes those, then releases the M0, so a
 * set magic proves the M0 ran our code and can reach DDR. It works without rpmsg, which makes it the first thing to look at
 * on a new board: `cat /sys/devices/platform/fff84000.mcu/status`.
 */
#define CATM0_STATUS_MAGIC 0x5453304du /* "M0ST" */

enum catm0_state {
	CATM0_ST_BOOT      = 1, /* clocks, time base, RTOS coming up        */
	CATM0_ST_WAIT_LINK = 2, /* waiting for Linux's rpmsg handshake      */
	CATM0_ST_LINKED    = 3, /* rpmsg up, endpoint announced, idle       */
	CATM0_ST_ACQUIRING = 4, /* START_ACQ received, streaming            */
	CATM0_ST_STALLED   = 0xE0, /* the 1 kHz task missed its deadline badly */
	CATM0_ST_FAULT     = 0xEF, /* HardFault: see fault_*; the core is parked */
};

enum catm0_tick_src {
	CATM0_TICK_SYSTICK = 1, /* Cortex-M0 SysTick, calibrated on TIMER5     */
	CATM0_TICK_TIMER4  = 2, /* fallback: TIMER0 channel 4 interrupt        */
};

#define CATM0_LOG_SIZE 3968u /* CATM0_STATUS_SIZE - 0x80 */

struct catm0_status {
	catm0_u32 magic;        /* 0x00 CATM0_STATUS_MAGIC */
	catm0_u32 abi;          /* 0x04 CATM0_ABI_VERSION */
	catm0_u32 fw_version;   /* 0x08 */
	catm0_u32 state;        /* 0x0c enum catm0_state */
	catm0_u32 heartbeat;    /* 0x10 +1 per 1 kHz cycle */
	catm0_u32 uptime_ms;    /* 0x14 */
	catm0_u32 core_hz;      /* 0x18 measured against the 24 MHz timer */
	catm0_u32 tick_src;     /* 0x1c enum catm0_tick_src */
	catm0_u32 link_ups;     /* 0x20 rpmsg handshakes seen */
	catm0_u32 rx_frames;    /* 0x24 good frames from the A7 */
	catm0_u32 rx_bad;       /* 0x28 rejected frames (CRC, length, type) */
	catm0_u32 tx_frames;    /* 0x2c frames handed to rpmsg */
	catm0_u32 tx_dropped;   /* 0x30 frames lost: queue or rpmsg buffers full */
	catm0_u32 enc_illegal;  /* 0x34 encoder transitions that skipped a state */
	catm0_u32 cpu_load_pct; /* 0x38 */
	catm0_u32 cycle_max_us; /* 0x3c longest 1 kHz cycle since boot */
	catm0_u32 fault_pc;     /* 0x40 */
	catm0_u32 fault_lr;     /* 0x44 */
	catm0_u32 fault_psr;    /* 0x48 */
	catm0_u32 fault_count;  /* 0x4c */
	catm0_u32 late_cycles;  /* 0x50 1 kHz cycles that started > 500 us late */
	catm0_u32 timer_hz;     /* 0x54 IN: clk_timer0_ch5 rate, set by the loader */
	catm0_u32 a7_addr;      /* 0x58 the A7's rpmsg address, 0 until it speaks */
	catm0_u32 hclk_hz;      /* 0x5c IN: hclk_m0 rate (the M0 core clock), set by the loader */
	catm0_u32 log_head;     /* 0x60 bytes ever written to log[] (mod 2^32) */
	catm0_u32 fault_ipsr;   /* 0x64 exception number of the fault (3 = HardFault) */
	catm0_u32 reserved1[6]; /* 0x68..0x7f */
	char log[CATM0_LOG_SIZE]; /* 0x80 ring: log[log_head % CATM0_LOG_SIZE] is next */
};

#ifndef __KERNEL__
_Static_assert(sizeof(struct catm0_image_info) == 64, "image info is 64 bytes");
_Static_assert(sizeof(struct catm0_status) == CATM0_STATUS_SIZE, "status page is 4 KiB");
#endif

#endif /* CATALYST_M0_ABI_H */
