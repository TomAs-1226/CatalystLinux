################################################################################
#
# catalyst-m0
#
################################################################################

# catalyst-m0 from userland/crates/m0-link, built inside the userland
# workspace exactly like catalyst-ledd (see there). No external crates: the
# two ioctls and poll(2) are raw libc FFI.
CATALYST_M0_VERSION = 0.1.0
CATALYST_M0_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_M0_SITE_METHOD = local
CATALYST_M0_LICENSE = MIT
CATALYST_M0_DEPENDENCIES = host-rustc

define CATALYST_M0_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p m0-link --bin catalyst-m0
endef

define CATALYST_M0_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/catalyst-m0 \
		$(TARGET_DIR)/usr/sbin/catalyst-m0
endef

$(eval $(generic-package))
