################################################################################
#
# catalyst-arc-run
#
################################################################################

# arc-run from userland/crates/arc-runtime (and catalyst-appkg, whose package
# and signature code it uses), built inside the userland workspace so the
# workspace's Cargo.lock pins the dependencies it lists. Not --locked: that
# lock file lags the workspace (crates added since are not in it), so cargo
# adds the missing entries to the build's copy and keeps every pinned
# version as it is. Cargo fetches only
# the crates arc-run needs, into Buildroot's cargo home in the download
# directory, so a second build finds them there.
#
# build-arc-image.sh copies userland/ next to os/ (without target/), which is
# where this points.
CATALYST_ARC_RUN_VERSION = 0.1.0
CATALYST_ARC_RUN_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_ARC_RUN_SITE_METHOD = local
CATALYST_ARC_RUN_LICENSE = MIT
CATALYST_ARC_RUN_DEPENDENCIES = host-rustc
CATALYST_ARC_RUN_RUST_DIR = $(@D)/target/$(RUSTC_TARGET_NAME)/release

define CATALYST_ARC_RUN_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p catalyst-arc-runtime --bin arc-run
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --release -p lsm6ds3 --example lsm6ds3
endef

# The crate's example program goes with it, to try on a fresh card:
#   arc-run sim /usr/share/catalyst-arc/examples/imu_broadcast.arc
#   arc-run run --allow-unsigned /usr/share/catalyst-arc/examples/imu_broadcast.arc
# and the board config's commented example (copy it to /data/catalyst/arc-board.conf).
define CATALYST_ARC_RUN_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(CATALYST_ARC_RUN_RUST_DIR)/arc-run $(TARGET_DIR)/usr/bin/arc-run
	# The IMU tool: who-am-i, a reading, the FIFO stream, a raw spidev read.
	$(INSTALL) -D -m 0755 $(CATALYST_ARC_RUN_RUST_DIR)/examples/lsm6ds3 $(TARGET_DIR)/usr/bin/catalyst-imu
	$(INSTALL) -D -m 0644 $(@D)/crates/arc-runtime/examples/imu_broadcast.arc \
		$(TARGET_DIR)/usr/share/catalyst-arc/examples/imu_broadcast.arc
	$(INSTALL) -D -m 0644 $(@D)/crates/arc-runtime/examples/arc-board.conf.example \
		$(TARGET_DIR)/etc/catalyst/arc-board.conf.example
endef

$(eval $(generic-package))
