/* SPDX-License-Identifier: BSD-3-Clause */
/*
 * rpmsg-lite platform layer for the RK3506 Cortex-M0.
 *
 * There are no interrupts: the link thread (app/link.c) polls the mailbox
 * and calls env_isr() for both virtqueues itself, always from thread
 * context. So "enable/disable interrupt" only has to be a no-op, and the
 * only real work here is turning a virtqueue kick into a mailbox write.
 * The M0 sees DDR at its physical address and has no cache, so address
 * translation is the identity and cache maintenance is empty.
 */
#include <stdint.h>
#include <rtthread.h>
#include "rpmsg_platform.h"
#include "rpmsg_env.h"
#include "board.h"

int32_t platform_init_interrupt(uint32_t vector_id, void *isr_data)
{
	env_register_isr(vector_id, isr_data);
	return 0;
}

int32_t platform_deinit_interrupt(uint32_t vector_id)
{
	env_unregister_isr(vector_id);
	return 0;
}

int32_t platform_interrupt_enable(uint32_t vector_id)
{
	(void)vector_id;
	return 0;
}

int32_t platform_interrupt_disable(uint32_t vector_id)
{
	(void)vector_id;
	return 0;
}

int32_t platform_in_isr(void)
{
	return rt_interrupt_get_nest() != 0;
}

/* Queue 0 (tvq) kick: we queued buffers for Linux to read.
 * Queue 1 (rvq) kick: we gave Linux's buffers back. */
void platform_notify(uint32_t vector_id)
{
	mbox_notify(RL_GET_Q_ID(vector_id));
}

void platform_time_delay(uint32_t num_msec)
{
	rt_thread_mdelay((rt_int32_t)num_msec);
}

void platform_map_mem_region(uint32_t vrt_addr, uint32_t phy_addr, uint32_t size, uint32_t flags)
{
	(void)vrt_addr;
	(void)phy_addr;
	(void)size;
	(void)flags;
}

void platform_cache_all_flush_invalidate(void)
{
}

void platform_cache_disable(void)
{
}

void platform_cache_flush(void *data, uint32_t len)
{
	(void)data;
	(void)len;
}

void platform_cache_invalidate(void *data, uint32_t len)
{
	(void)data;
	(void)len;
}

uintptr_t platform_vatopa(void *addr)
{
	return (uintptr_t)addr;
}

void *platform_patova(uintptr_t addr)
{
	return (void *)addr;
}

int32_t platform_init(void)
{
	return 0;
}

int32_t platform_deinit(void)
{
	return 0;
}
