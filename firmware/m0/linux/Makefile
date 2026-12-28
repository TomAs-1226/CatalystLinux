# SPDX-License-Identifier: GPL-2.0-only
# Out-of-tree build of the Catalyst Arc M0 loader. Buildroot's kernel-module
# infrastructure runs this with KERNELDIR set; by hand:
#   make -C <kernel build dir> M=$PWD ARCH=arm CROSS_COMPILE=... modules
obj-m += catalyst-arc-m0.o
ccflags-y += -I$(src)/../include
