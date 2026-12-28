################################################################################
#
# catalyst-arc-m0
#
################################################################################

# The M0 firmware and its Linux loader, both from firmware/m0 in this
# repository. The firmware is built with Buildroot's Arm GNU bare-metal
# toolchain (host-arm-gnu-toolchain, arm-none-eabi 13.2.rel1) against
# RT-Thread and rpmsg-lite at the commits firmware/m0/build.sh pins, fetched
# here as archives (EXTRA_DOWNLOADS, checked by the .hash file). Only the
# parts the firmware uses are unpacked. The RT-Thread archive is large
# (~480 MiB, all of its BSPs); it is downloaded once into the download dir.
CATALYST_ARC_M0_VERSION = 1.0.0
CATALYST_ARC_M0_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../firmware/m0
CATALYST_ARC_M0_SITE_METHOD = local
CATALYST_ARC_M0_LICENSE = Apache-2.0 (firmware, RT-Thread), BSD-3-Clause (rpmsg-lite and its port), MIT (protocol code), GPL-2.0 (loader module)
CATALYST_ARC_M0_DEPENDENCIES = host-arm-gnu-toolchain

# Keep in step with RTT_COMMIT / RL_COMMIT in firmware/m0/build.sh.
CATALYST_ARC_M0_RTT_COMMIT = ddf52e2cdd977f14fc04035c88672ac204aec713
CATALYST_ARC_M0_RL_COMMIT = c0c56dc4e7cf09586196daee41f909e39a948f98
CATALYST_ARC_M0_EXTRA_DOWNLOADS = \
	https://github.com/RT-Thread/rt-thread/archive/$(CATALYST_ARC_M0_RTT_COMMIT).tar.gz \
	https://github.com/nxp-mcuxpresso/rpmsg-lite/archive/$(CATALYST_ARC_M0_RL_COMMIT).tar.gz

CATALYST_ARC_M0_MODULE_SUBDIRS = linux

# A local package (SITE_METHOD = local) has no download step, so Buildroot
# never fetches EXTRA_DOWNLOADS for it. Fetch them here with Buildroot's own
# DOWNLOAD (cached in the download dir, checked against the .hash file).
define CATALYST_ARC_M0_FETCH_DEPS
	$(foreach f,$(CATALYST_ARC_M0_EXTRA_DOWNLOADS),$(call DOWNLOAD,$(f))$(sep))
endef
CATALYST_ARC_M0_PRE_BUILD_HOOKS += CATALYST_ARC_M0_FETCH_DEPS

define CATALYST_ARC_M0_BUILD_CMDS
	rm -rf $(@D)/deps
	mkdir -p $(@D)/deps/rt-thread $(@D)/deps/rpmsg-lite
	tar -xzf $(CATALYST_ARC_M0_DL_DIR)/$(CATALYST_ARC_M0_RTT_COMMIT).tar.gz \
		-C $(@D)/deps/rt-thread --strip-components=1 \
		rt-thread-$(CATALYST_ARC_M0_RTT_COMMIT)/LICENSE \
		rt-thread-$(CATALYST_ARC_M0_RTT_COMMIT)/include \
		rt-thread-$(CATALYST_ARC_M0_RTT_COMMIT)/src \
		rt-thread-$(CATALYST_ARC_M0_RTT_COMMIT)/libcpu/arm/cortex-m0
	tar -xzf $(CATALYST_ARC_M0_DL_DIR)/$(CATALYST_ARC_M0_RL_COMMIT).tar.gz \
		-C $(@D)/deps/rpmsg-lite --strip-components=1
	cd $(@D) && OUT=$(@D)/build CROSS_COMPILE=$(HOST_DIR)/bin/arm-none-eabi- \
		RTTHREAD_DIR=$(@D)/deps/rt-thread RPMSG_LITE_DIR=$(@D)/deps/rpmsg-lite \
		bash ./build.sh
	$(TARGET_CC) $(TARGET_CFLAGS) $(TARGET_LDFLAGS) -std=gnu11 -I$(@D)/app \
		$(@D)/tools/m0ctl.c $(@D)/app/proto.c -o $(@D)/build/m0ctl
endef

define CATALYST_ARC_M0_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0644 $(@D)/build/arc-m0.bin \
		$(TARGET_DIR)/lib/firmware/catalyst/arc-m0.bin
	$(INSTALL) -D -m 0755 $(@D)/build/m0ctl $(TARGET_DIR)/usr/bin/m0ctl
endef

$(eval $(kernel-module))
$(eval $(generic-package))
