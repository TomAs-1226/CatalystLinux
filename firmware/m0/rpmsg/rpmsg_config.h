/* SPDX-License-Identifier: BSD-3-Clause */
/*
 * rpmsg-lite configuration for the Catalyst Arc M0 (remote) talking to
 * Linux's drivers/rpmsg/rockchip_rpmsg_mbox.c (master). The buffer geometry
 * must match that driver: 64 buffers per ring, 512-byte buffers (496 payload
 * + 16 header), vrings 0x8000 apart, 0x1000 aligned.
 */
#ifndef RPMSG_CONFIG_H_
#define RPMSG_CONFIG_H_

#define RL_MS_PER_INTERVAL                     (1)
#define RL_BUFFER_PAYLOAD_SIZE                 (496U)
#define RL_BUFFER_COUNT                        (64U)
#define RL_API_HAS_ZEROCOPY                    (0)
#define RL_USE_STATIC_API                      (1)
#define RL_CLEAR_USED_BUFFERS                  (0)
#define RL_USE_DCACHE                          (0)   /* the M0 has no cache */
#define RL_USE_MCMGR_IPC_ISR_HANDLER           (0)
#define RL_USE_ENVIRONMENT_CONTEXT             (0)
#define RL_DEBUG_CHECK_BUFFERS                 (0)
/* Linux's mailbox-3 B2A handler expects this (it reclaims its TX buffers). */
#define RL_ALLOW_CONSUMED_BUFFERS_NOTIFICATION (1)
#define RL_ALLOW_CUSTOM_SHMEM_CONFIG           (0)
/* No printf on the M0. */
#define RL_ASSERT(x)                           do { if (!(x)) { __asm volatile ("udf #0"); } } while (0)

#endif /* RPMSG_CONFIG_H_ */
