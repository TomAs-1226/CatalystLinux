################################################################################
#
# catalyst-demo
#
################################################################################

# catalyst-demo from userland/apps/demo, built inside the userland workspace
# like catalyst-cpu (see there). Depends on the benchmark, catalyst-nt,
# sensor-merge and imu-fusion crates.
CATALYST_DEMO_VERSION = 0.1.0
CATALYST_DEMO_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_DEMO_SITE_METHOD = local
CATALYST_DEMO_LICENSE = MIT
CATALYST_DEMO_DEPENDENCIES = host-rustc

define CATALYST_DEMO_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p catalyst-demo --bin catalyst-demo
endef

define CATALYST_DEMO_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/catalyst-demo \
		$(TARGET_DIR)/usr/bin/catalyst-demo
endef

$(eval $(generic-package))
