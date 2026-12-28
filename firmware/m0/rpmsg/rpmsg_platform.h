/* SPDX-License-Identifier: BSD-3-Clause */
/*
 * rpmsg-lite platform layer for the RK3506 Cortex-M0 (remote side). The
 * prototypes are rpmsg-lite's platform interface; the implementation is
 * rpmsg_platform.c.
 */
#ifndef RPMSG_PLATFORM_H_
#define RPMSG_PLATFORM_H_

#include <stdint.h>

#define VRING_ALIGN       (0x1000U)
#define VRING_SIZE        (0x8000UL)
#define RL_VRING_OVERHEAD (2UL * VRING_SIZE)

/* Vector ids: (link_id << 1) | queue. Link 3 uses ids 6 (tvq) and 7 (rvq). */
#define RL_GET_VQ_ID(link_id, queue_id) (((queue_id)&0x1U) | (((link_id) << 1U) & 0xFFFFFFFEU))
#define RL_GET_LINK_ID(id)              (((id)&0xFFFFFFFEU) >> 1U)
#define RL_GET_Q_ID(id)                 ((id)&0x1U)

#define RL_PLATFORM_RK3506_M0_LINK_ID (3U) /* DT rockchip,link-id */
#define RL_PLATFORM_HIGHEST_LINK_ID   (3U)
#define RL_PLATFORM_MAX_ISR_COUNT     (8U)

int32_t platform_init_interrupt(uint32_t vector_id, void *isr_data);
int32_t platform_deinit_interrupt(uint32_t vector_id);
int32_t platform_interrupt_enable(uint32_t vector_id);
int32_t platform_interrupt_disable(uint32_t vector_id);
int32_t platform_in_isr(void);
void platform_notify(uint32_t vector_id);
void platform_time_delay(uint32_t num_msec);
void platform_map_mem_region(uint32_t vrt_addr, uint32_t phy_addr, uint32_t size, uint32_t flags);
void platform_cache_all_flush_invalidate(void);
void platform_cache_disable(void);
void platform_cache_invalidate(void *data, uint32_t len);
void platform_cache_flush(void *data, uint32_t len);
uintptr_t platform_vatopa(void *addr);
void *platform_patova(uintptr_t addr);
int32_t platform_init(void);
int32_t platform_deinit(void);

#endif /* RPMSG_PLATFORM_H_ */
