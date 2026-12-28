################################################################################
#
# catalyst-telemetryd
#
################################################################################

# telemetryd (userland/crates/telemetryd) and catalyst-bench
# (userland/crates/benchmark), built inside the userland workspace as
# catalyst-ghostd is: pinned by its Cargo.lock, crates fetched by cargo into
# Buildroot's cargo home in the download directory. The dashboard page is
# compiled into telemetryd (include_str!), so there is nothing else to install.
CATALYST_TELEMETRYD_VERSION = 0.1.0
CATALYST_TELEMETRYD_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_TELEMETRYD_SITE_METHOD = local
CATALYST_TELEMETRYD_LICENSE = MIT
CATALYST_TELEMETRYD_DEPENDENCIES = host-rustc

define CATALYST_TELEMETRYD_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p telemetryd --bin telemetryd
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p benchmark --bin catalyst-bench
endef

define CATALYST_TELEMETRYD_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/telemetryd $(TARGET_DIR)/usr/bin/telemetryd
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/catalyst-bench $(TARGET_DIR)/usr/bin/catalyst-bench
endef

$(eval $(generic-package))
