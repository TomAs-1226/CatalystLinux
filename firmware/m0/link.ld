/* SPDX-License-Identifier: Apache-2.0 */
/*
 * Catalyst Arc M0 firmware layout.
 *
 * The A7 copies the image to SRAM 0xfff84000 and OP-TEE (SIP_MCU_CFG,
 * CODE_START_ADDR) maps the M0's address 0 onto it, so the firmware is
 * linked at 0 and the whole 32 KiB window is code, data and stacks.
 * See firmware/m0/README.md, "Memory map", for where these numbers come from.
 *
 * .data runs in place. tools/mkimage.py also stores a pristine copy of its
 * initial values in .data_shadow, and Reset_Handler copies that back at every
 * reset, so releasing the M0 from reset again (without reloading the image)
 * restarts the firmware from a clean state.
 */
OUTPUT_FORMAT("elf32-littlearm")
OUTPUT_ARCH(arm)
ENTRY(Reset_Handler)

MEMORY
{
    TCM (rwx) : ORIGIN = 0x00000000, LENGTH = 32K
}

__msp_size = 0x300;  /* handler stack: SysTick, PendSV, faults, boot code */

SECTIONS
{
    .vectors 0x0 :
    {
        KEEP(*(.vectors))
        . = 0xC0;
        KEEP(*(.image_info))
        . = 0x100;
    } > TCM

    .text :
    {
        *(.text .text.*)
        *(.rodata .rodata.*)
        . = ALIGN(4);
    } > TCM

    .ARM.exidx :
    {
        *(.ARM.exidx* .gnu.linkonce.armexidx.*)
    } > TCM

    .data : ALIGN(4)
    {
        __data_start = .;
        *(.data .data.*)
        . = ALIGN(4);
        __data_end = .;
    } > TCM

    .data_shadow (NOLOAD) : ALIGN(4)
    {
        __data_shadow = .;
        . = . + SIZEOF(.data);
    } > TCM

    .bss (NOLOAD) : ALIGN(8)
    {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(8);
        __bss_end = .;
    } > TCM

    .msp_stack (NOLOAD) : ALIGN(8)
    {
        __msp_bottom = .;
        . = ORIGIN(TCM) + LENGTH(TCM);
        __msp_top = .;
    } > TCM

    ASSERT(__msp_top - __msp_bottom >= __msp_size, "M0 image does not fit in 32 KiB with its handler stack")

    /DISCARD/ : { *(.ARM.attributes) *(.comment) *(.note*) }
}
