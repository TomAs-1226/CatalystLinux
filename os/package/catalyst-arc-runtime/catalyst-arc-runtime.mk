################################################################################
#
# catalyst-arc-runtime
#
################################################################################

# Raised with each change to the program: a new version is a new build
# directory, so the next image build compiles it afresh by itself.
CATALYST_ARC_RUNTIME_VERSION = 1.1
CATALYST_ARC_RUNTIME_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/package/catalyst-arc-runtime/src
CATALYST_ARC_RUNTIME_SITE_METHOD = local
CATALYST_ARC_RUNTIME_LICENSE = MIT

# Three small C files, no library beyond musl: the interpreter (arc.c), the
# board hooks (platform.c, which talks to libgpiod's tools, IIO sysfs and
# socketcan), and the command entry (main.c, which unpacks the .arc package
# with BusyBox's gzip+tar). tests/run.sh tests the first and last on a
# computer (scripts/test-arc.sh runs it).
define CATALYST_ARC_RUNTIME_BUILD_CMDS
	$(TARGET_CC) $(TARGET_CFLAGS) -std=c99 -Wall -Wextra -O2 \
		-o $(@D)/arc $(@D)/main.c $(@D)/arc.c $(@D)/platform.c
endef

# The board's example program (board/catalyst-arc/examples-arc), packed as a
# user packs one, so `arc run /usr/share/catalyst-arc/examples/blink-and-report.arc`
# works on a fresh card; its source sits next to it to read.
CATALYST_ARC_RUNTIME_EXAMPLES = $(BR2_EXTERNAL_CATALYST_PATH)/board/catalyst-arc/examples-arc

define CATALYST_ARC_RUNTIME_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/arc $(TARGET_DIR)/usr/bin/arc
	$(INSTALL) -d $(TARGET_DIR)/usr/share/catalyst-arc/examples/blink-and-report
	$(INSTALL) -m 0644 $(CATALYST_ARC_RUNTIME_EXAMPLES)/manifest $(CATALYST_ARC_RUNTIME_EXAMPLES)/main.arc \
		$(TARGET_DIR)/usr/share/catalyst-arc/examples/blink-and-report/
	tar -C $(CATALYST_ARC_RUNTIME_EXAMPLES) --owner=0 --group=0 --numeric-owner --mtime=@0 \
		-cf - manifest main.arc | gzip -9n >$(TARGET_DIR)/usr/share/catalyst-arc/examples/blink-and-report.arc
endef

$(eval $(generic-package))
