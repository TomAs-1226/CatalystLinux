################################################################################
#
# catalyst-can-probe
#
################################################################################

# catalyst-can-probe from userland/crates/arc-can, built inside the userland
# workspace as catalyst-arc-run is (see there). arc-can has no dependencies.
CATALYST_CAN_PROBE_VERSION = 0.1.0
CATALYST_CAN_PROBE_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_CAN_PROBE_SITE_METHOD = local
CATALYST_CAN_PROBE_LICENSE = MIT
CATALYST_CAN_PROBE_DEPENDENCIES = host-rustc

define CATALYST_CAN_PROBE_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p arc-can --bin catalyst-can-probe
endef

define CATALYST_CAN_PROBE_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/catalyst-can-probe \
		$(TARGET_DIR)/usr/sbin/catalyst-can-probe
endef

$(eval $(generic-package))
