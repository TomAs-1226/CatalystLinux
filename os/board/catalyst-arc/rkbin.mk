# Buildroot's package override file for the Catalyst Arc (BR2_PACKAGE_OVERRIDE_FILE).
#
# Buildroot 2026.08.1's rockchip-rkbin pins an rkbin commit whose RK3506 blobs
# are older (DDR init v1.05, OP-TEE v2.00) than the ones the Arc is built with.
# scripts/build-arc-image.sh fetches the two blobs and the licence from
# rockchip-linux/rkbin at 3e288fe814e059dd06833495f845cab04ac20a5c, checks
# their SHA-256, and puts them here, in the build's output directory, in
# rkbin's own layout; the package is then built from that directory.
ROCKCHIP_RKBIN_OVERRIDE_SRCDIR = $(BASE_DIR)/catalyst-rkbin
