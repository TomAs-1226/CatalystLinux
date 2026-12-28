################################################################################
#
# catalyst-cpu
#
################################################################################

# catalyst-cpu from userland/crates/arc-cpu, built inside the userland
# workspace as catalyst-can-probe is (see there). arc-cpu has no dependencies.
CATALYST_CPU_VERSION = 0.1.0
CATALYST_CPU_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_CPU_SITE_METHOD = local
CATALYST_CPU_LICENSE = MIT
CATALYST_CPU_DEPENDENCIES = host-rustc

define CATALYST_CPU_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p arc-cpu --bin catalyst-cpu
endef

define CATALYST_CPU_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/catalyst-cpu \
		$(TARGET_DIR)/usr/sbin/catalyst-cpu
endef

$(eval $(generic-package))
