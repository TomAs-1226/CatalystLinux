################################################################################
#
# catalyst-ghostd
#
################################################################################

# ghostd from userland/apps/ghostd, built inside the userland workspace as
# catalyst-arc-run is (see there): pinned by its Cargo.lock (not --locked), crates
# fetched by cargo into Buildroot's cargo home in the download directory.
CATALYST_GHOSTD_VERSION = 0.1.0
CATALYST_GHOSTD_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_GHOSTD_SITE_METHOD = local
CATALYST_GHOSTD_LICENSE = MIT
CATALYST_GHOSTD_DEPENDENCIES = host-rustc

define CATALYST_GHOSTD_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p catalyst-ghostd --bin ghostd
endef

define CATALYST_GHOSTD_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/ghostd $(TARGET_DIR)/usr/bin/ghostd
endef

$(eval $(generic-package))
