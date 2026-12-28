################################################################################
#
# catalyst-nt-web
#
################################################################################

# nt-web (userland/apps/nt-web), built inside the userland workspace as
# catalyst-telemetryd is: pinned by its Cargo.lock, crates fetched by cargo
# into Buildroot's cargo home in the download directory. The page is compiled
# into the binary (include_str!), so there is nothing else to install.
CATALYST_NT_WEB_VERSION = 0.1.0
CATALYST_NT_WEB_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_NT_WEB_SITE_METHOD = local
CATALYST_NT_WEB_LICENSE = MIT
CATALYST_NT_WEB_DEPENDENCIES = host-rustc

define CATALYST_NT_WEB_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p catalyst-nt-web --bin nt-web
endef

define CATALYST_NT_WEB_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/nt-web $(TARGET_DIR)/usr/bin/nt-web
endef

$(eval $(generic-package))
