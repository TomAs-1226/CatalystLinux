################################################################################
#
# catalyst-ledd
#
################################################################################

# catalyst-ledd from userland/crates/ledd, built inside the userland workspace
# exactly like catalyst-cpu (see there). No external crate dependencies: it
# reads sysfs / evdev directly with std.
CATALYST_LEDD_VERSION = 0.1.0
CATALYST_LEDD_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_LEDD_SITE_METHOD = local
CATALYST_LEDD_LICENSE = MIT
CATALYST_LEDD_DEPENDENCIES = host-rustc

define CATALYST_LEDD_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p catalyst-ledd --bin ledd
endef

define CATALYST_LEDD_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/ledd \
		$(TARGET_DIR)/usr/sbin/catalyst-ledd
endef

$(eval $(generic-package))
