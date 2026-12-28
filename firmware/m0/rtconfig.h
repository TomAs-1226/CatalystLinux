/* SPDX-License-Identifier: Apache-2.0 */
/*
 * RT-Thread kernel configuration for the Catalyst Arc M0 firmware. Written by
 * hand (no Kconfig/SCons): only the kernel proper is built, no device
 * framework, no shell, no heap. Every kernel object is static.
 */
#ifndef RT_CONFIG_H__
#define RT_CONFIG_H__

#define RT_NAME_MAX              8
#define RT_CPUS_NR               1
#define RT_ALIGN_SIZE            4
#define RT_THREAD_PRIORITY_8
#define RT_THREAD_PRIORITY_MAX   8
#define RT_TICK_PER_SECOND       1000
#define RT_USING_OVERFLOW_CHECK
#define RT_USING_HOOK
#define RT_HOOK_USING_FUNC_PTR
#define RT_USING_IDLE_HOOK
#define RT_IDLE_HOOK_LIST_SIZE   2
#define IDLE_THREAD_STACK_SIZE   384

#define RT_USING_SEMAPHORE

/* rt_kprintf() goes to the log ring in the status page (bsp/board.c). */
#define RT_USING_CONSOLE
#define RT_CONSOLEBUF_SIZE       96
#define RT_KLIBC_USING_VSNPRINTF_STANDARD_OFF

#define RT_VER_NUM               0x50202
#define RT_BACKTRACE_LEVEL_MAX_NR 4

#define ARCH_ARM
#define ARCH_ARM_CORTEX_M
#define ARCH_ARM_CORTEX_M0

#endif /* RT_CONFIG_H__ */
