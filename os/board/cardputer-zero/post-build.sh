#!/bin/sh
# Runs on the target tree before the root filesystem image is made.
set -eu

BUILD="${CATALYST_BUILD:-$HOME/catalyst-linux-build}"
SHELL_BIN="$BUILD/out/catalyst-shell"
UPDATE_BIN="$BUILD/out/catalyst-update"
AI_BIN="$BUILD/out/ai"
UI_BIN="$BUILD/out/catalyst-ui"
PLAY_BIN="$BUILD/out/catalyst-play"
COMPANION_BIN="$BUILD/out/catalyst-companiond"

if [ ! -x "$SHELL_BIN" ] || [ ! -x "$UPDATE_BIN" ] || [ ! -x "$AI_BIN" ] || [ ! -x "$UI_BIN" ] || [ ! -x "$PLAY_BIN" ] || [ ! -x "$COMPANION_BIN" ]; then
	echo "catalyst-shell has not been built: run scripts/build-image.sh toolchain, then scripts/build-shell.sh" >&2
	exit 1
fi
install -D -m 0755 "$SHELL_BIN" "$TARGET_DIR/usr/bin/catalyst-shell"
# The clipboard for scripts and the Terminal: the shell by another name.
ln -sf catalyst-shell "$TARGET_DIR/usr/bin/catalyst-clip"
install -D -m 0755 "$UPDATE_BIN" "$TARGET_DIR/usr/bin/catalyst-update"
install -D -m 0755 "$AI_BIN" "$TARGET_DIR/usr/bin/ai"
# The handheld's own screens for apps that are shell scripts.
install -D -m 0755 "$UI_BIN" "$TARGET_DIR/usr/bin/catalyst-ui"
# Music's player (decodes and plays a song; reads and writes its tags).
install -D -m 0755 "$PLAY_BIN" "$TARGET_DIR/usr/bin/catalyst-play"
# Catalyst Companion's side: the Windows app finds, pairs with and talks to it.
install -D -m 0755 "$COMPANION_BIN" "$TARGET_DIR/usr/bin/catalyst-companiond"
# The Catalyst bridge (1.6.0): catalyst-bridge, the robot's side for Catalyst
# Code on the iPad, is the shell by another name; catalyst-host, Catalyst
# Code's own host, is built from a copy of Catalyst Code on the build
# machine (scripts/build-host.sh) and left out, with its service, without it.
ln -sf catalyst-shell "$TARGET_DIR/usr/bin/catalyst-bridge"
HOST_BIN="$BUILD/out/catalyst-host"
if [ -x "$HOST_BIN" ]; then
	install -D -m 0755 "$HOST_BIN" "$TARGET_DIR/usr/bin/catalyst-host"
else
	rm -f "$TARGET_DIR/usr/bin/catalyst-host"
	echo "post-build: warning: no catalyst-host built (scripts/build-host.sh, CATALYST_HOST_SRC): the image has catalyst-bridge but no host for the iPad" >&2
fi
# The key the app catalogue is signed with: without it the catalogue
# installs nothing (scripts/pack-catalogue.sh makes one).
if [ ! -s "$TARGET_DIR/etc/catalyst/apps.pub" ]; then
	echo "post-build: no app catalogue key in the image (scripts/pack-catalogue.sh makes one): the catalogue will install nothing" >&2
fi

# llama.cpp's tools: only llama-server is used (the on-device model, 7 MB
# with its libraries, libmtmd among them); the rest (cli, bench, quantize,
# perplexity, tts…) would be another 41 MB of the image for nothing.
for tool in "$TARGET_DIR"/usr/bin/llama-*; do
	if [ -e "$tool" ] && [ "${tool##*/}" != llama-server ]; then
		rm -f "$tool"
	fi
done
rm -f "$TARGET_DIR"/usr/bin/convert_hf_to_gguf.py

# Which version this is and when it was built, for updates to compare
# against (scripts/release.sh sets both; a plain build is the base version,
# built now).
VERSION="${CATALYST_VERSION:-$(cat "$BR2_EXTERNAL_CATALYST_PATH/VERSION")}"
BUILT_AT="${CATALYST_BUILD_TIME:-$(date +%s)}"
mkdir -p "$TARGET_DIR/etc/catalyst" "$TARGET_DIR/boot"
# `built` is the same moment as UTC words BusyBox's date -s reads: the clock
# never starts earlier than this (catalyst-early).
printf 'version=%s\nbuild=%s\nbuilt=%s\n' "$VERSION" "$BUILT_AT" "$(date -u -d "@$BUILT_AT" '+%Y-%m-%d %H:%M:%S')" > "$TARGET_DIR/etc/catalyst/version"
# What changed in each version, for Settings › About › Update history and
# the "What's new" shown once after an update: read on the handheld, offline.
install -D -m 0644 "$BR2_EXTERNAL_CATALYST_PATH/CHANGELOG.md" "$TARGET_DIR/usr/share/catalyst/changelog.md"
if [ ! -s "$TARGET_DIR/etc/catalyst/update.pub" ]; then
	echo "post-build: no update key in the image (scripts/release.sh makes one): it will refuse every update" >&2
fi

for f in etc/init.d/catalyst-early etc/init.d/catalyst-shell etc/init.d/catalyst-late etc/init.d/catalyst-net \
	etc/init.d/catalyst-wifi etc/init.d/catalyst-ssh etc/init.d/catalyst-update etc/init.d/catalyst-usb \
	usr/sbin/catalyst-ssh-toggle usr/sbin/catalyst-net usr/sbin/catalyst-grow-data usr/sbin/catalyst-wifi-toggle \
	usr/sbin/catalyst-usb usr/sbin/catalyst-power usr/sbin/catalyst-time usr/share/udhcpc/default.script.d/50-catalyst-time \
	usr/libexec/catalyst/git-credential etc/init.d/catalyst-tailscale usr/sbin/catalyst-tailscale \
	etc/init.d/catalyst-zram etc/init.d/catalyst-audio usr/sbin/catalyst-audio etc/init.d/catalyst-bluetooth usr/sbin/catalyst-bluetooth \
	etc/init.d/catalyst-companion etc/init.d/catalyst-serial usr/sbin/catalyst-grove \
	etc/init.d/catalyst-host usr/share/udhcpc/default.script.d/60-catalyst-ssid; do
	chmod 0755 "$TARGET_DIR/$f"
done
mkdir -p "$TARGET_DIR/data"

# TLS: ChaCha20-Poly1305 asked for first. The A53 has no AES instructions,
# so AES-GCM (OpenSSL's first choice, which YouTube's, Google's video,
# Cloudflare's and GitHub's servers all take) runs in software at several
# times ChaCha's cost per byte; listed first, ChaCha is what each of them
# takes. Every program using OpenSSL follows it (curl for Music and updates,
# Python for yt-dlp, git). Only the order of TLS 1.3's three suites changes.
SSLCNF="$TARGET_DIR/etc/ssl/openssl.cnf"
if [ -f "$SSLCNF" ] && ! grep -q '^\[catalyst_tls\]' "$SSLCNF"; then
	sed -i '/^\[openssl_init\]/a ssl_conf = catalyst_ssl' "$SSLCNF"
	cat >>"$SSLCNF" <<'TLS'

[catalyst_ssl]
system_default = catalyst_tls

[catalyst_tls]
Ciphersuites = TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384
TLS
fi

# Sound: ALSA's configuration is written at boot by catalyst-audio (the
# speaker's, or Bluetooth headphones in front of it while they are the
# output), so /etc/asound.conf leads to where it is written.
ln -sfn /run/catalyst-audio/asound.conf "$TARGET_DIR/etc/asound.conf"
# Bluetooth's pairings live on the data partition, since / is read-only.
mkdir -p "$TARGET_DIR/var/lib"
rm -rf "$TARGET_DIR/var/lib/bluetooth"
ln -sfn /data/bluetooth "$TARGET_DIR/var/lib/bluetooth"

# The time zone: /etc/localtime leads to the one chosen in setup or Settings,
# a link on /data to its rules (none chosen: no file there, and the time is
# UTC). The second copy of every zone, with leap seconds ("right"), which
# nothing here reads, goes.
ln -sfn /data/catalyst/localtime "$TARGET_DIR/etc/localtime"
rm -f "$TARGET_DIR/etc/timezone"
rm -rf "$TARGET_DIR/usr/share/zoneinfo/right"

# The CardputerZero's CM0 carries a CYW43439 radio (brcmfmac asks for
# brcm/brcmfmac43439-sdio.raspberrypi,0-compute-module.*, then the plain
# name). Its firmware, clm_blob and board settings are in cypress/ (from
# Raspberry Pi's firmware-nonfree, with their licence); the names the
# driver asks for lead there, as Raspberry Pi OS lays them out.
for ext in bin clm_blob txt; do
	for name in brcmfmac43439-sdio brcmfmac43439-sdio.raspberrypi,0-compute-module; do
		ln -sfn "../cypress/cyfmac43439-sdio.$ext" "$TARGET_DIR/lib/firmware/brcm/$name.$ext"
	done
done

# --- what runs at boot, and in what order ---
#
#   sysinit   /sys and /dev
#   boot      catalyst-early (panel and key drivers, storage), catalyst-shell
#   default   catalyst-late (clock, hotplug, log), sound, network, Wi-Fi, SSH, USB, Tailscale,
#             Bluetooth, serial login, catalyst-host
#
# The shell is on screen before anything in "default" starts. Buildroot's
# stock set (two dozen services meant for a general machine, several of which
# fail on a read-only root) is replaced outright.
R="$TARGET_DIR/etc/runlevels"
rm -rf "$R"
mkdir -p "$R/sysinit" "$R/boot" "$R/default" "$R/shutdown" "$R/nonetwork"
link() { ln -sf "/etc/init.d/$2" "$R/$1/$2"; }
link sysinit sysfs
link sysinit devfs
link boot catalyst-early
link boot catalyst-shell
link default catalyst-late
link default catalyst-audio
link default catalyst-net
link default catalyst-wifi
link default catalyst-ssh
link default catalyst-update
link default catalyst-usb
link default catalyst-tailscale
link default catalyst-zram
link default catalyst-bluetooth
link default catalyst-companion
# Catalyst Code's host, for the iPad: always on, as the catalyst user, when
# the image has it.
if [ -x "$TARGET_DIR/usr/bin/catalyst-host" ]; then
	link default catalyst-host
fi
# The Grove port's login, only while the port is the console (not the smart
# camera's): catalyst-serial, in place of the plain agetty.ttyAMA0.
link default catalyst-serial
link shutdown killprocs
link shutdown mount-ro

# Service scripts nothing above uses: OpenRC reads every one of them at each
# boot to work out the order, so the unused ones are pure delay. Among them
# are the Dropbear and cron scripts that would start those at every boot
# (SSH is only ever started by catalyst-ssh, when it is switched on).
# What a runlevel above links is kept (so a service added there is never
# taken out by mistake), with agetty, which agetty.ttyAMA0 is a link to.
for script in "$TARGET_DIR"/etc/init.d/*; do
	name=$(basename "$script")
	case "$name" in
	agetty | functions.sh) continue ;;
	esac
	[ -n "$(find "$R" -name "$name" 2>/dev/null)" ] && continue
	rm -f "$script"
done

# Libraries the toolchain and packages bring along that no program here
# loads (checked with readelf by scripts/inspect-image.sh). libgcc_s stays
# (the shell and plain C programs link it), as do libatomic (curl and libcurl
# link it), the C++ runtime (Mesa's shader compiler and libcamera are C++)
# and ncurses with its form, menu and panel libraries (vim, nano, htop, tmux
# and Python's curses use them). libturbojpeg is libjpeg-turbo's other API
# (catalyst-camera writes photos through libjpeg itself).
for lib in libgomp libkmod libpsx libss libturbojpeg \
	libnl-route-3 libnl-idiag-3 libnl-nf-3 libnl-xfrm-3; do
	rm -f "$TARGET_DIR"/lib/$lib.so* "$TARGET_DIR"/usr/lib/$lib.so*
done
# OpenGL ES 1, which Mesa builds alongside ES 2; nothing here draws with it.
rm -f "$TARGET_DIR"/usr/lib/libGLESv1_CM.so*

# Git as the handheld uses it: the one `git` program (status, log, diff,
# fetch and pull are built into it) and its HTTPS transport. Each tool below
# carries its own 2.3 MB copy of git's library, or needs Perl, which is not
# here: mail, a git server and daemon, the dumb-HTTP walker, the bridges to
# SVN, CVS and Perforce, merge-tool wrappers, gitweb. About 20 MB.
GIT_CORE="$TARGET_DIR/usr/libexec/git-core"
if [ -d "$GIT_CORE" ]; then
	for tool in git-imap-send git-http-fetch git-http-push git-daemon git-http-backend git-shell scalar \
		git-sh-i18n--envsubst git-p4 git-send-email git-svn git-archimport git-cvsimport git-cvsserver \
		git-cvsexportcommit git-instaweb git-web--browse git-mergetool git-mergetool--lib git-difftool--helper; do
		rm -f "$GIT_CORE/$tool"
	done
	rm -rf "$GIT_CORE/mergetools"
	rm -f "$TARGET_DIR/usr/bin/git-cvsserver" "$TARGET_DIR/usr/bin/git-shell" "$TARGET_DIR/usr/bin/scalar"
	rm -rf "$TARGET_DIR/usr/share/perl5" "$TARGET_DIR/usr/share/gitweb"
fi

# The SSH keys for root live on the data partition, since / is read-only.
mkdir -p "$TARGET_DIR/root"
rm -rf "$TARGET_DIR/root/.ssh"
ln -s /data/ssh "$TARGET_DIR/root/.ssh"

cat > "$TARGET_DIR/etc/os-release" <<OS
NAME="Catalyst Linux"
ID=catalyst
PRETTY_NAME="Catalyst Linux"
OS
