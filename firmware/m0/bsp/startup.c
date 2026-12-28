/* SPDX-License-Identifier: Apache-2.0 */
/*
 * Catalyst Arc M0: vector table, image header, reset and fault handling.
 *
 * Only SysTick and PendSV (RT-Thread's context switch) are used. No NVIC
 * interrupt is ever enabled, so every external vector points at a handler
 * that records the surprise and parks.
 */
#include <stdint.h>
#include <rtthread.h>
#include "board.h"
#include "rk3506_m0.h"

#ifndef FW_VERSION
#define FW_VERSION 0x00010000u
#endif
#ifndef FW_BUILD_ID
#define FW_BUILD_ID "catalyst-arc-m0 dev"
#endif

extern uint32_t __msp_top[], __data_start[], __data_end[], __data_shadow[];
extern uint32_t __bss_start[], __bss_end[];

void Reset_Handler(void);
void m0_fault_handler(void);
void Unexpected_Handler(void);
void PendSV_Handler(void);   /* RT-Thread, libcpu/arm/cortex-m0/context_gcc.S */
/* RT-Thread's own HardFault_Handler (context_gcc.S) prints and spins; ours
 * records the fault in the status page instead, so it has its own name. */
void SysTick_Handler(void);  /* bsp/board.c */
int rtthread_startup(void);  /* bsp/board.c */

typedef void (*vector_t)(void);

__attribute__((section(".vectors"), used))
const vector_t vector_table[48] = {
	(vector_t)(uintptr_t)__msp_top,
	Reset_Handler,
	Unexpected_Handler, /* NMI */
	m0_fault_handler,
	0, 0, 0, 0, 0, 0, 0,
	Unexpected_Handler, /* SVCall */
	0, 0,
	PendSV_Handler,
	SysTick_Handler,
	/* 32 external interrupts, none enabled */
	Unexpected_Handler, Unexpected_Handler, Unexpected_Handler, Unexpected_Handler,
	Unexpected_Handler, Unexpected_Handler, Unexpected_Handler, Unexpected_Handler,
	Unexpected_Handler, Unexpected_Handler, Unexpected_Handler, Unexpected_Handler,
	Unexpected_Handler, Unexpected_Handler, Unexpected_Handler, Unexpected_Handler,
	Unexpected_Handler, Unexpected_Handler, Unexpected_Handler, Unexpected_Handler,
	Unexpected_Handler, Unexpected_Handler, Unexpected_Handler, Unexpected_Handler,
	Unexpected_Handler, Unexpected_Handler, Unexpected_Handler, Unexpected_Handler,
	Unexpected_Handler, Unexpected_Handler, Unexpected_Handler, Unexpected_Handler,
};

/* Read by the Linux loader before it lets the image near the M0;
 * tools/mkimage.py fills in image_size and crc32. */
__attribute__((section(".image_info"), used))
const struct catm0_image_info image_info = {
	.magic = CATM0_IMAGE_MAGIC,
	.abi = CATM0_ABI_VERSION,
	.fw_version = FW_VERSION,
	.image_size = 0,
	.crc32 = 0,
	.status_phys = CATM0_STATUS_PHYS,
	.shmem_phys = CATM0_SHMEM_PHYS,
	.link_id = CATM0_RPMSG_LINK_ID,
	.build_id = FW_BUILD_ID,
};

void Reset_Handler(void)
{
	uint32_t *s, *d;

	__asm volatile ("cpsid i");
	/* Restore .data from its pristine copy, then clear .bss: a restart
	 * through the reset line alone must look exactly like a fresh load. */
	for (s = __data_shadow, d = __data_start; d < __data_end;)
		*d++ = *s++;
	for (d = __bss_start; d < __bss_end;)
		*d++ = 0;
	rtthread_startup();
	for (;;)
		__asm volatile ("wfi");
}

/* ---- faults --------------------------------------------------------------- */

static void park(uint32_t pc, uint32_t lr, uint32_t psr, uint32_t ipsr)
{
	__asm volatile ("cpsid i");
	REG32(SYST_CSR) = 0;
	g_status->fault_pc = pc;
	g_status->fault_lr = lr;
	g_status->fault_psr = psr;
	g_status->fault_ipsr = ipsr;
	g_status->fault_count = g_status->fault_count + 1;
	g_status->state = CATM0_ST_FAULT;
	/* No self-reset: SYSRESETREQ's reach on this SoC is unknown and the
	 * watchdogs belong to Linux. Linux sees state FAULT (and the missing
	 * TELEMETRY), falls back to its own sensing, and may restart us. */
	for (;;)
		__asm volatile ("wfi");
}

/* Called with the exception frame (r0-r3, r12, lr, pc, xpsr). */
__attribute__((used)) void fault_record(uint32_t *frame)
{
	uint32_t ipsr;

	__asm volatile ("mrs %0, ipsr" : "=r"(ipsr));
	/* If the stack pointer is unusable, still record the exception number. */
	if ((uintptr_t)frame < 0x100u || (uintptr_t)frame > 0x7FE0u)
		park(0xFFFFFFFFu, 0, 0, ipsr & 0x3Fu);
	park(frame[6], frame[5], frame[7], ipsr & 0x3Fu);
}

__attribute__((naked)) void m0_fault_handler(void)
{
	__asm volatile (
		"movs r0, #4          \n"
		"mov  r1, lr          \n"
		"tst  r0, r1          \n"
		"beq  1f              \n"
		"mrs  r0, psp         \n"
		"b    fault_record    \n"
		"1:                   \n"
		"mrs  r0, msp         \n"
		"b    fault_record    \n");
}

/* NMI, SVCall and every external interrupt: none should ever fire. */
__attribute__((naked)) void Unexpected_Handler(void)
{
	__asm volatile ("b m0_fault_handler\n");
}
