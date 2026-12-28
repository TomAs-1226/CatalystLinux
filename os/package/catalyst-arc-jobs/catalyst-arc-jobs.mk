################################################################################
#
# catalyst-arc-jobs
#
################################################################################

# arc-jobs (userland/apps/arc-jobs), built inside the userland workspace as
# catalyst-ghostd is: pinned by its Cargo.lock, crates fetched by cargo into
# Buildroot's cargo home in the download directory. Built with the workspace's
# arc-jobs profile (the release build with panic = "unwind"), so a job that
# panics is answered as an error instead of ending the service.
CATALYST_ARC_JOBS_VERSION = 0.1.0
CATALYST_ARC_JOBS_SITE = $(BR2_EXTERNAL_CATALYST_PATH)/../userland
CATALYST_ARC_JOBS_SITE_METHOD = local
CATALYST_ARC_JOBS_LICENSE = MIT
CATALYST_ARC_JOBS_DEPENDENCIES = host-rustc

define CATALYST_ARC_JOBS_BUILD_CMDS
	cd $(@D) && $(TARGET_MAKE_ENV) $(TARGET_CONFIGURE_OPTS) $(PKG_CARGO_ENV) \
		cargo build --locked --profile arc-jobs -p arc-jobs --bin arc-jobs
endef

define CATALYST_ARC_JOBS_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/arc-jobs/arc-jobs $(TARGET_DIR)/usr/bin/arc-jobs
endef

$(eval $(generic-package))
