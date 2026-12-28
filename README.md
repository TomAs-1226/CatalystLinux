# Catalyst Linux

A custom Linux distribution for the M5Stack CardputerZero (Raspberry Pi CM0,
512 MB RAM, 320 × 170 non-touch LCD, 46-key keyboard): a pocket companion for
robots running [FRC Catalyst](https://github.com/TomAs-1226/FrcCatalyst) 2.0 on
Systemcore, and a pocket developer machine. Its GUI is Bezel and Detent, drawn
natively: by the processor, with the VideoCore GPU taking the glass and the
windows that grow out of tiles whenever it is there.

## What is here

| Path | What it is |
| --- | --- |
| `userland/crates/detent` | Detent's spring model in Rust: every vocabulary, closed-form, interruptible. |
| `userland/crates/bezel` | Bezel on the CPU: tonal surfaces, the two type voices, Material Symbols, and the full glass pass (refraction, frost, edge light, groups, shadow). |
| `userland/crates/nt4` | A NetworkTables 4.1 client: one thread, read-only, reconnects on its own. |
| `userland/crates/apriltag` | AprilTag detection: AprilRobotics' C library (3.4.5, BSD 2-Clause, vendored with the 36h11 family FRC uses) behind a small flat shim, with each tag's pose. |
| `userland/apps/shell` | `catalyst-shell`: the start animation, first-boot setup, Home, search, the glance page, the control centre, recent apps, the built-in apps (Robot, Health, Logs with its trends, Schedule, Tables, Loop, Motors, Console, Terminal, Files, Git, Catalogue, Monitor, Net tools, Connect, Actions, Camera, Photos, AprilTag, Graphs, Pit, Batteries, Scout, Strategy, Team, Remote, Level, Compass, Weather, Calculator, Clock, Notes, Units, Mech, Gamepad, HTTP, Share, Browse, Rulebook, Assistant, Claude, Web, Music, Settings) and the launcher for external ones. |
| `userland/apps/update` | `catalyst-update`: system updates on the handheld (A/B, tried once, rolled back if it does not come up), and the release tool that makes and signs them. |
| `userland/crates/claude-bridge` | Claude from the handheld, the laptop's side: Claude Code's sessions listed, continued and started through the `claude` CLI, its permission prompts sent to the handheld, all sealed end to end. Catalyst Companion runs it (`--claude-bridge`). |
| `shots/1.2-claude/` | The handheld's Claude app (`--claude-shots`) and the laptop's bridge window (`catalyst-companion --claude-shot`). |
| `userland/apps/flasher` | Catalyst Flasher: the newest release onto an SD card in one go. |
| `userland/assets/app-icon` | Catalyst's icon (the FrcCatalyst bolt) at each size Windows uses, built into the simulator; `assets/` holds it for Raspberry Pi Imager's listing. |
| `os/` | The Buildroot external tree: board config, kernel and BusyBox fragments, M5Stack driver package, OpenRC services, image layout. |
| `scripts/` | Build-machine setup, shell cross-build, kernel and image builds, image checks, the emulator harness, the simulator, the catalogue packer. |
| `userland/crates/kit` | Catalyst Kit: write an app that looks and moves like the shell's own (pages, rows, the island, the focus ring, springs, the keys, the look in use, the panel taken and given back), and `catalyst-ui`, the same screens for shell scripts. |
| `userland/crates/appkg` | App packages: the app file, the signed and repeatable packages, the catalogue's index; and `catalyst-pack`, which makes and signs them. |
| `userland/catalogue/` | The catalogue's apps written with Catalyst Kit: Sudoku, Battleship, Typing and Orbits (rebuilt from the CardputerZero app store) and Hello, the example. |
| `catalyst-apps/` | The app catalogue, meant to become its own repository (`TomAs-1226/catalyst-apps`): each app's folder (app file, icon, licence), and `STORE.md`, M5Stack's app store surveyed. Packed and signed into `dist/`, published as a release. |
| `work/FrcCatalyst` | A clone of FrcCatalyst carrying the Agent log routes, uncommitted (not part of this repo). |
| `shots/start/` | The start animation as an animated PNG, and stills of it. |
| `shots/tour/` | Screenshots of every screen, rendered by `catalyst-shell --shots`. |
| `shots/looks/` | Home, Robot and Settings › Appearance in eight looks (`--looks`). |
| `shots/clipboard/` | The clipboard's history, quick capture, the Terminal's copy mode and their shortcuts, in both looks at each text size, dark and light, and their motion (`--clip-shots`). |
| `shots/flasher/` | Catalyst Flasher's screens (`catalyst-flasher --shot`). |
| `shots/motion/` | Each kind of motion as a strip of frames 50 ms apart and an animated PNG, and the Home settings (`--motion`). |
| `shots/vm/` | The same shell as the ARM build on the image's own kernel, in the emulator. |
| `shots/1.2-pixel/`, `shots/1.2-film/` | The Camera's pixel mode (each palette, dither and size, its pickers, the flash, its keys, a picture in Photos) and the film looks (each look, the grain's choice, the glow, the editor), dark and light at each text size (`--camera-pixel-shots`, `--camera-film-shots`). |
| `shots/1.3-pixel/`, `shots/1.3-pixel-quality/` | Pixel mode's 1.4.0 additions (the auto and print palettes, a loop recording, the date stamp, a loop in Photos and the album, every palette and dither), dark and light at each text size; and its before and after on photographs (`--camera-pixel-shots`, the ignored test `quality_shots`). |
| `shots/1.5-phone-gallery/` | The phone gallery's sheet on the handheld (sharing, phones connected, its keys, no network, stopped, the Bezel theme) and the album's hint and Share's row that lead to it, dark and light at each text size (`--gallery-shots`, which also writes the page a phone gets as files to open in a browser). |
| `tools/bake3d/` | The Robot app's robot in 3D: Numbers' bake, the packer, and a team's own from its CAD (see *The robot in three dimensions*). |
| `shots/3d-preview/` | The robot in 3D to look at before it ships: `index.html`. |
| `os/board/catalyst-arc/`, `os/configs/catalyst_arc_defconfig` | Catalyst Linux for the Catalyst Arc board (RK3506G2), headless: its device trees, U-Boot, services and card layout. See *Catalyst Arc* below. |
| `scripts/build-arc-image.sh`, `scripts/check-arc-dts.sh` | The Arc's card image in one command, and its device tree's warning check. |

## Decisions

Buildroot · 64-bit · musl · OpenRC · read-only root with a writable `/data`
partition · two systems on the card, updated over the air as Android does
(A/B, tried once, kept only if it comes up) · Rust · full Bezel drawn by its
own renderer on the processor (NEON where it counts), with
the GPU (Mesa's vc4 driver, OpenGL ES 2) taking the glass and growing windows
when it draws them as the processor does · core apps built into one
shell, extra apps as separate full-screen programs · SSH in the image but off
until switched on · the kernel trimmed of what costs memory, with every USB
driver kept as a loadable file · Latin-only fonts · HTTPS through curl on
OpenSSL (from 0.4.2; mbedTLS before, which left curl with no certificates
to trust), shared by updates, git, the schedule, Weather, the assistant and
the catalogue · keys for online
services set in first-boot setup (from the handheld or a computer), in
Settings, or read from a file.

## Catalyst Arc

The `arc` branch adds a second board: the
[Catalyst Arc](https://github.com/TomAs-1226/CatalystArc), an RK3506G2 robot
co-processor (three 32-bit Cortex-A7 cores, 128 MB in the package) that boots
from microSD. Its system is Catalyst Linux with no screen at all:
`os/configs/catalyst_arc_defconfig` and `os/board/catalyst-arc/`.

**What it keeps from the CardputerZero's system:** Buildroot 2026.08.1, musl
(Bootlin's armv7-eabihf toolchain), OpenRC, a read-only root with `/data` for
what must last (grown over the whole card on first boot), the A/B card layout
(boot, system A, system B, data), and SSH (Dropbear, key-only).

**What it leaves out:** the shell and every app, Bezel and Detent, the
display, GPU, sound, keyboard, Wi-Fi, Bluetooth, camera and battery, and the
kernel drivers for them.

**The updater does not carry over.** `catalyst-update` relies on the Raspberry
Pi firmware's `tryboot` (`config.txt`'s `[tryboot]` and `os_prefix`) to try a
new system once, and on the shell to confirm it came up. The Arc boots through
U-Boot, which has neither. The card keeps the two slots, and `boot.scr` already
starts the slot `slot.txt` names, falling back to the other one if that slot's
kernel is missing. A tried-once flag, with U-Boot's boot counter or an
environment on the card, and a headless confirmation are still to be written.
Until then, a second system is written by hand.

### What it is built from, and why

| Part | Source | Why |
| --- | --- | --- |
| Kernel | [armbian/linux-rockchip](https://github.com/armbian/linux-rockchip) `rk-6.1-rkr7.2` at `05cf3e64` (Linux 6.1.172), `rk3506_defconfig` plus `linux.fragment` | Mainline Linux (7.4-rc6 on 2026-12-12) has the RK3506's clocks, pin control and GMAC, but no `rk3506.dtsi` and no RK3506 support in the USB 2 PHY, CAN FD or SARADC drivers. Rockchip's 6.1 has all of them, and Armbian already boots the same chip from SD with it (Luckfox Lyra Plus). |
| U-Boot | Mainline v2026.07 plus Armbian's three RK3506 patches (`uboot/patches/`, by Jonas Karlman and Austin Lane, from armbian/build `591e9f42`) | Mainline has the RK3506's SoC code (DRAM, clocks, pins) but no device tree. Those patches add it, along with OP-TEE loading. This is mainline's standard boot (`boot.scr`), not Rockchip's vendor U-Boot with its own packing tools. |
| DDR init, OP-TEE | [rockchip-linux/rkbin](https://github.com/rockchip-linux/rkbin) at `3e288fe8`: `rk3506_ddr_750MHz_v1.08.bin`, `rk3506_tee_v2.50.bin` | Binary only, from Rockchip. Their licence (rkbin's `LICENSE`, shipped with them) allows use and redistribution and forbids reverse engineering. OP-TEE provides PSCI, which starts the second and third cores. Buildroot's own `rockchip-rkbin` pins an older commit (v1.05 and v2.00), so `rkbin.mk` overrides it with these two files, fetched and SHA-256-checked by the build script. |
| Userland | Buildroot packages: BusyBox, OpenRC, Dropbear, e2fsprogs, iproute2, can-utils, libgpiod 1.x (2.x needs kernel headers newer than the toolchain's 5.4), i2c-tools | Each was checked with workwall before it was added. |

The card, from the start:

| Where | What |
| --- | --- |
| 32 KiB | `u-boot-rockchip.bin`: DDR init, U-Boot SPL, OP-TEE and U-Boot. It is not a partition; the Boot ROM looks here (sector 64). |
| Partition 1, from 16 MiB | Boot (FAT, 64 MB): `boot.scr`, `slot.txt`, `slot-a/` (zImage and dtb), `slot-b/`. |
| Partitions 2 and 3 | System A and system B (ext4, 256 MB each, read-only when running). |
| Partition 4 | Data (ext4, 64 MB in the image, grown to the card's end on first boot). |

OP-TEE keeps the first MiB of RAM, so the kernel sees memory from 1 MiB.
U-Boot reports it that way. The zImage decompressor reads that start from the
device tree and unpacks the kernel at 2 MiB, clear of OP-TEE.

### The board, as the device tree describes it

`os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts` (Linux) and
`uboot/rk3506-catalyst-arc.dts` (U-Boot: the console, the card, the BOOT
button, the LED and the USB-C port only).

| What | Where | In Linux |
| --- | --- | --- |
| Console | UART0, pins 123/124, 1,500,000 baud | `ttyS0`, a root login with no password (`catalyst-console`). Boot messages appear from the first instruction (`earlycon`). |
| microSD | pins 35–41, 4 bits | `mmcblk0`, treated as fixed: the root is on it, so the card-detect switch (GPIO2_C0, `SD_DET`) is not relied on. |
| USB-C | OTG0, device | A network adapter (the Arc at 192.168.7.1, DHCP gives the computer 192.168.7.2) and a serial console (`ttyGS0`), together by default. Change it with `catalyst-usb both\|network\|serial\|off`. |
| USB-A | OTG1, host, VBUS always on | Drivers for drives, USB serial adapters and USB Ethernet are modules, loaded when a device is plugged in. |
| Ethernet | LAN8720A on RMII1, PHY address 0, 50 MHz reference from the PHY (`clock_in_out = "input"`) | `eth0`: DHCP, or 10.TE.AM.78 with no DHCP server (the team number goes in `/data/catalyst/robot`). |
| CAN FD | CAN0 on RM_IO13 (TX, pin 5) and RM_IO12 (RX, pin 6), TI TCAN3413 transceiver, 300 MHz CAN clock | `can0`, up from boot in the robot's mode: `auto` listens, sending nothing, in 1 Mbit/s CAN FD with an 8, 5 or 2 Mbit/s data phase and in 1 Mbit/s classic CAN, and sets the one the robot's traffic proves. Pin a mode with `catalyst-can-set 1000000 5000000` (or `1000000` for classic); `catalyst-status can-mode` shows what was chosen. 8 Mbit/s runs at 7.89 Mbit/s (the clock cannot make 8 exactly); 2 and 5 are exact. |
| IMU | LSM6DS3TR-C on SPI1 (RM_IO26–28), CS GPIO1_C0, INT GPIO1_C1 | `st_lsm6dsx` (IIO: `/sys/bus/iio/devices/`), loaded at boot. |
| FLOW header | SPI1, CS GPIO0_A0, INT GPIO0_A1 | `/dev/spidev1.1`, plus the GPIO line `FLOW_INT`. |
| Qwiic | I2C0 on RM_IO24/25, 400 kHz | `/dev/i2c-0`. |
| Sensor ports | DI1–DI8 (GPIO0_C5…B6), through a 74LVC245 | GPIO inputs with no pulls, named: `gpioget $(gpiofind DI1)`. |
| Status LED | GPIO1_B5, active high | `red:status`, heartbeat. U-Boot turns it on, so a lit LED with no heartbeat means U-Boot ran and Linux did not. |
| ADC | SARADC, Vref 1.8 V | `iio:device*`: IN2 is VBAT (×11), IN3 is AIN (×5.7). |
| CPU | 0.94 V fixed core | Operating points above 1.2 GHz are disabled. |

To log in over SSH, put a public key in a file called `authorized_keys` on the
card's boot drive. It is added at every start. Or log in on the serial console
and add the key to `/data/ssh/authorized_keys`.

### Build the card image

One command, on any Linux machine with Buildroot's usual host tools. It
fetches Buildroot, the blobs and the sources at pinned versions, checks the
device tree, builds, and writes `build-arc/out/catalyst-linux-<version>-arc.img`
with a `.sha256` beside it:

```
bash scripts/build-arc-image.sh
```

On the compute pool, from this laptop. On the t5810 a build takes about 25
minutes once its downloads (about 560 MB) are cached; a first build adds the
time to fetch them.

```powershell
pool push $HOME\dev\_worktrees\CatalystLinux-arc -H t5810
```
```powershell
pool run -H t5810 --dir CatalystLinux-arc -- bash scripts/build-arc-image.sh
```
```powershell
pool pull CatalystLinux-arc build-arc/out $HOME\dev\_worktrees\CatalystLinux-arc -H t5810
```

The last puts the image in `build-arc\out\` of the checkout, which git ignores.

`scripts/check-arc-dts.sh <kernel source>` compiles the device tree with the
warnings a kernel `make W=1 dtbs` enables. It fails on any warning about a node
the Arc's tree adds or changes. The build runs it twice: before the kernel
build (with Buildroot's dtc) and after it (with the kernel's own), and saves
the second result in `build-arc/out/dts-check.txt`.

### Write the card on Windows

Use [Raspberry Pi Imager](https://www.raspberrypi.com/software/): choose *Use
custom* under the operating system, pick the `.img`, pick the card, and write.
Skip its customisation step, which is only for Raspberry Pi OS. balenaEtcher
works the same way. Windows then offers to format the card's other
partitions: say no. To add an SSH key, put the card back in and copy
`authorized_keys` onto the drive labelled `ARC-BOOT`.

### What is verified, and what is not

**Verified on 2026-12-13, by building:** `scripts/build-arc-image.sh` ran to
the end from a clean copy of the branch on the t5810. That took 24 minutes,
with the toolchain, kernel and U-Boot downloads already cached. It produced
`catalyst-linux-1.6.1-arc.img` (656 MB). The image was then inspected:

- U-Boot SPL 2026.07, with Rockchip's DDR init v1.08 and OP-TEE v2.50 inside,
  sits at 32 KiB.
- The four partitions are where `genimage.cfg` puts them.
- The boot partition holds `boot.scr`, `slot.txt` (`slot=a`) and
  `slot-a/zImage` with `rk3506g-catalyst-arc.dtb`.
- The root filesystem (14 MB) starts only the headless services.
- Every option in `linux.fragment` that matters (CAN FD, the IMU, dwc2 in both
  roles, the LAN8720A's driver, ext4 built in, no FIQ debugger, no DRM or
  sound) is in the kernel as built.
- The compiled device tree has CAN0 in FD mode, memory from 1 MiB, the PHY
  clock as an input, and the named lines.

`check-arc-dts.sh` found **no warning about any node the Arc's tree adds or
changes**. It runs with the W=1 checks on, both with Buildroot's dtc and with
the kernel's. The 21 warnings it does list are all in Rockchip's own
`rk3502.dtsi`/`rk3506.dtsi` (their clocks, display and DSMC nodes).

**Not verified, because no board has arrived:** that the image boots, and that
any peripheral works. The Boot ROM taking U-Boot from the card, the DDR
blob's training on this board's DDR3L, OP-TEE, the console at 1.5 Mbaud,
Ethernet with the clock from the PHY, CAN FD, the IMU, USB in both roles, the
sensor ports, the LED and the ADC are all untested. Each line in the table
above was written from the schematic's pin map and Rockchip's pin tables,
none of it on the hardware. On a first power-up, these are the most likely
to need a change:

- **The RMII clock.** The reference comes from the PHY. If `eth0` does not
  come up, check that the GMAC is taking the clock from the pin (GRF
  `SOC_CON11` bit 5).
- **CAN FD.** Rockchip's `rk3506.dtsi` names the controller classic CAN. The
  Arc uses the same driver's FD mode (`rockchip,rk3576-canfd`). Rockchip's
  own boards for this chip do not, so FD mode on the RK3506 is the Arc's
  assumption. The bus errors `ip -statistics` reports, and the automatic
  choice of rates, rely on the kernel patch that makes the driver count
  them (`linux/patches/0002`): check that a wrong rate shows errors.
- **The SD card-detect polarity.** Linux does not use the detect switch.
  `SD_DET` can be read as a GPIO to find its polarity.

## Try it on any Windows PC

Download **[catalyst-sim.exe](https://github.com/TomAs-1226/CatalystLinux/releases/latest/download/catalyst-sim.exe)**
from the newest release and double-click it. The simulator opens on the demo
robot every time (a team number typed in setup is saved but the demo stays),
starting with first-boot setup as a new handheld does, and runs at the PC's
full speed in step with its screen. It is one file with nothing to install:
its fonts, icons and C runtime are inside it. What it saves (settings, the
robot's address, keys) goes in `%LOCALAPPDATA%\CatalystLinux`. It is not
signed, so Windows may stop it the first time: *More info*, then *Run
anyway*. From a terminal it takes the shell's own options: `--no-intro`,
`--setup`, `--light`, `--speed device` (paced as the handheld, see below),
`--robot 5805` (a real robot instead of the demo), `--arrive 5`.

## Computer companion

**catalyst-companion.exe**, in each release, reaches the handheld from a
Windows computer: signing in, music, files, settings, updates and backups,
with a real keyboard and mouse.

1. On the handheld: Settings › Computer companion › Pair a computer. It
   shows a six-digit code for five minutes.
2. On the computer: open Catalyst Companion. It finds the handheld on the
   same Wi-Fi network, or over the USB cable (Settings › USB set to
   network, 192.168.7.1). Choose it and type the code. That is the only
   time: from then on it connects by itself.

Then, on its pages:

- **Sign-ins.** *Sign in with Google* opens a small window on YouTube
  Music's sign-in. Once you are signed in it closes by itself: the app reads
  that window's cookies (WebView2's cookie manager, HTTP-only ones too) and
  sends them to the handheld, which checks them as Set up from a computer
  does and keeps them in `/data/music/cookies.txt` (0600). On the computer
  they stay only in that window's own browser profile
  (`%LOCALAPPDATA%\Catalyst Companion\YouTube Music`), which *Sign out*
  deletes; they are never logged. For GitHub, *Use this computer's GitHub
  sign-in* asks first, then takes `gh auth token` (GitHub CLI) or Git
  Credential Manager's github.com sign-in, checks whose it is with GitHub,
  and sets the handheld's GitHub key. *Paste a token* takes one by hand.
- **Music.** Drop MP3, M4A, FLAC or Opus files on the window (or *Add
  songs…*): they go to `/data/music/library/From computer`, and Music
  indexes them by their tags like any other song. The library can be
  browsed and any song downloaded.
- **Files.** Match logs, photos, screenshots and notes, to
  `Downloads\Catalyst` on the computer.
- **Settings.** The team, a Wi-Fi network, the keys, the look and the
  choices, by the same fields as Set up from a computer. Only what changed
  is sent.
- **System.** Check for, install and restart into a system update
  (`catalyst-update`). *Back up* saves `/data` as a zip in
  `Documents\Catalyst backups`, leaving out caches, downloaded updates, the
  pairing and YouTube Music's sign-in (keep the zip private: it holds the
  keys and Wi-Fi passwords). *Restore* puts a backup back and restarts the
  handheld.

**How it is kept safe.** The handheld's side is `catalyst-companiond` (the
`catalyst-companion` service), off when switched off in Settings ›
Computer companion; on, it sleeps until asked, at a low priority. It speaks
only TLS 1.3, with a certificate of its own made the first time a computer
pairs (and again once every computer is unpaired). The code never crosses
the network: both ends run SPAKE2 with it and each proves it has the same
key over the certificate it sees, so someone listening learns nothing to
try codes against, and someone in the middle is found out. A code allows
five tries. Pairing gives the computer a random 256-bit token, which every
request carries; the handheld keeps only its SHA-256 (in
`/data/companion/computers.json`), and the computer keeps it encrypted to
its Windows account (DPAPI) with the certificate it pinned. Settings ›
Computer companion lists the computers paired; Enter twice unpairs one.

**Signing in to GitHub with a code** (the device flow) needs an OAuth
app's client ID, which a release does not carry until one is registered:
on github.com, Settings › Developer settings › OAuth Apps › New OAuth App
(any homepage and callback URL, such as the repository's), tick *Enable
Device Flow*, and copy its Client ID (not a secret). Build with
`CATALYST_GITHUB_CLIENT_ID` set to it (`scripts/release.sh` passes it on),
or put it in a file named `github-client-id` beside
`catalyst-companion.exe` or in `%APPDATA%\Catalyst Companion`. The app then
offers *Sign in with a code*: it opens github.com/login/device and shows the
code to type there.

## Try the UI on this PC

```powershell
.\scripts\run-sim.ps1               # the panel at 4x, a demo robot, at the handheld's estimated speed
.\scripts\run-sim.ps1 -Speed worse  # slower than the handheld, to see whether it still holds up
.\scripts\run-sim.ps1 -Speed pc     # as fast as this PC goes, in step with its screen
.\scripts\run-sim.ps1 -Robot 5805   # a real robot: team number, IP or hostname
.\scripts\run-sim.ps1 -Setup        # first-boot setup, as on a new handheld
.\scripts\run-sim.ps1 -Arrive 5     # the demo robot plugged in, back from a match, after 5 s
.\scripts\run-sim.ps1 -NoIntro      # straight to Home, without the start animation
```

Arrow keys or `F` `X` `Z` `C` (the keys that carry the arrows on the
Cardputer) move, Enter opens, Esc goes back. On Home, Left and Right go
through the apps in order (on to the next row, and the next page), Up and
Down within a page. Ctrl-Enter searches from any screen (Space on Home too).
Ctrl-Space brings the control centre down over any screen, and Ctrl-Tab the
recent apps; Left from Home's first tile is the glance page. Ctrl-C and
Ctrl-V copy and paste (Ctrl-Shift-C and V in a terminal), Ctrl-Shift-H
brings up the clipboard's history and Ctrl-Shift-N quick capture, from any
screen. `?` held for five seconds on any screen that
is not taking text brings up the list of shortcuts (the island counts down
from the first second; a `?` typed in passing does nothing). The window
shows what the panel shows: 16-bit colour, dithered as on the device.

A held key repeats on the shell's own clock, the same on the handheld and in
the simulator: once as it lands, then after 0.4 s about 13 times a second,
so a list can be run through without racing to its end. Only keys that move
or type repeat; Enter, Esc and the shortcuts count once a press. (The
kernel's repeats on the handheld, 30 a second, are let go.)

At `-Speed pc` (and in the packed simulator) frames keep time with the PC's
screen, 60 a second on most. Otherwise the simulator holds itself to the
handheld's speed, which is at most 40 frames a second: the processor work is
stretched 20 times (40 at `worse`) and each frame waits 15 ms (25) for the
panel, and the window title shows frames per second, the cost of a frame and
how busy the handheld's processor would be. Those factors are estimates until
a CardputerZero has been measured with `catalyst-shell --bench`. At them, an
idle screen costs nothing, and a screen showing live robot data keeps the
processor about 6% busy (and is only sent to the panel when the picture
actually changed).

The simulator is built with its own profile (`cargo run --profile sim`): the
same optimisation where it counts, compiled in pieces. The device build makes
one large unit, which Rust 1.92 on Windows fails to compile.

## Help, About and developer options

- **The tour.** Once first-boot setup is done, a tour of the keys follows as
  Home arrives (and Settings › Help › Take the tour runs it again): the
  screen dims, a spotlight glides to each thing in turn (the apps, the
  island, the page dots) and a card says what it is and what the keys do.
  Enter goes on, Left goes back, Esc skips it.
- **Shortcuts.** `?` held for five seconds over any screen not taking text,
  or Settings › Help › Keyboard shortcuts: every key by where it works,
  drawn as keycaps, ending with the keyboard itself (the modifiers, and
  Fn's keys). Where text is typed (search, a text field, the terminal), `?`
  is only ever typed.
- **The keys of the handheld.** There are no arrow keys: F, X, Z and C are
  up, down, left and right wherever text is not being typed, and Backspace
  is Back. In a text field (and the terminal) they type, and Fn with them
  gives the arrows. Sym's layer types the symbols printed on the keys: its
  key codes are ones the keyboard's driver borrows from keys the CardputerZero
  does not have, so the shell maps them back, as M5Stack's own system does with
  a console keymap (only for the built-in keyboard: a USB keyboard's keys
  are their own). Fn + Backspace is Delete, Fn + K and N are Home and End
  (the first and last row of a list), Fn + L and M are Page Up and Down, Fn
  with the number row is F1 to F10 (O and P are F11 and F12: htop's F10
  quits it), and Fn + U and I set the brightness over any screen.
- **About**, laid out as Android's "About phone": the handheld's name large
  at the top with Catalyst's icon (the header folds away as the list goes
  down), its model, the Catalyst Linux version (a page of its own: channel,
  build date, kernel, shell, graphics), the update history (every version's
  notes; see *Update logs*), its status, the open-source licences, and the
  build number at the bottom.
- **Developer options.** As on Android, pressing Enter on Build number seven
  times makes you a developer (the island counts down the last presses), and
  Settings gains Developer options: an animation scale (0.5× to 10× slower,
  to study motion frame by frame; Android's animator duration scale) and
  Show key presses (each key on a keycap at the bottom of the screen, for
  testing the keyboard and for recordings). Switched off, they go again.
- As on Android, the version hides an Easter egg.

## Starting up, and setting up

Every start opens with the Catalyst mark (the bolt of FrcCatalyst's own
logo, drawn as vector artwork on its dark ground): a trail of light sweeps in
from the lower left and strikes the middle, the bolt ignites white-hot and
cools to crimson with a flash and a ring going out, then rises to make room
as "Catalyst" (bold) and "Linux" (thin) set themselves under it and the
crimson rule draws across. It gives way to Home as the tiles cascade in.
Before it, the panel stays dark. The backlight is not lit until the first
frame is on the panel, and then it rises to the brightness kept in the
settings. The kernel's console is not drawn on the panel; it goes to the
serial port only. So nothing the panel held from power-on, and no boot
text, ever shows. Every part arrives on Detent's springs by Bezel's roles; the trail alone
accelerates, since it is thrown rather than placed. Any key skips it.
`catalyst-shell --start-movie file.png` renders it as an animated PNG
(`shots/start/`).

The first start continues into **setup**, which owns the whole panel the way
a computer's own setup does: no island, no status, the brand's ground, each
page's title, words and rows rising in one after another from the side the
page came from. Pages of choices already made (keys, choices, power, the
look, the hardware found) start on Next, so Enter goes straight on and Up
goes into them; once Wi-Fi joins, its page says so a moment and setup
carries on by itself. "Hi." offers three ways on:

- **Set up here**: Wi-Fi first (its radio is switched on as the page
  arrives, so the networks are listed by the time they are asked for, and
  off again if the page is passed by without joining one), the hardware
  check (below), the keyboard lesson (below), the team number (the robot's
  address follows from it), the handheld's name and time zone, keys for
  online services, a page of choices (open
  Robot on link, the match report, SSH, the calm version), battery and power
  (the screen-off time, the battery saver at 20%, Wi-Fi in standby, and lift
  to wake where there is a motion sensor), and the look (accent, mode, text size,
  Home's style, with a live picture of Home), then "Just a moment…", "You're
  all set." and Home. The pages are one list in `setup.rs` (`FLOW`): Next goes
  one along, Esc one back, Tab skips one, and the progress marks count them.
- **Set up from a computer**: the handheld shows its address, as text and a
  QR code, and a six-digit code. Any browser on the same network (the
  Ethernet cable, or Wi-Fi) gets one page asking for all of the above plus an
  SSH public key, typed on a real keyboard. Nothing listens on the network
  except while that page is offered, for ten minutes at most; five wrong
  codes close it. It is plain HTTP on the local network, so keys cross it
  unencrypted: use it on the robot's cable or a network you trust. Settings ›
  Set up from a computer offers it again later. With no network yet, the
  page offers to join Wi-Fi there (or take a cable), and opens by itself
  once there is an address. When the browser sends the form, the handheld
  shows each item arriving (team, networks, keys shown only by their last
  four characters, look, choices), then "Just a moment…". Each browser
  connection gets its own thread, so a spare connection the browser opened
  early and left idle cannot hold up the one carrying the form.
- **Set up later**: straight to Home; everything is in Settings.

`/data/catalyst/setup-done` marks setup as done.

**The hardware check** comes first, and is in Settings › About too. Each part
of the handheld is looked for and shown on a chip:

- the battery's fuel gauge;
- storage;
- the clock chip;
- the Wi-Fi radio;
- the Ethernet adapter (behind the USB switch, which must be to the right);
- the camera;
- the motion sensor, and the compass where the unit has one;
- infrared.

A found part is ticked. A missing one is amber, and the line under the title
says what was found or what to try. Enter on Keys opens a line to type that
uses every letter and digit, and Keys is ticked once the line is typed whole.
Parts that come late are looked for again every few seconds: the motion
sensor starts a moment after the shell, and the adapter appears when the
switch moves.

**The keyboard lesson** is five short cards, each with a little practice
that ticks off as it is done (Enter always goes on, so nobody is held up, and
Tab skips the lesson): Shift, Fn and Sym, and their three ways (tapped: for
the next key only, its light blinking slowly; tapped twice: locked on until
tapped again, its light flickering; held: while held, its light on), as the
keyboard's driver does them; F X Z C as the arrows outside typing, with a
ring to move; a capital with Shift and a symbol with Sym; in a text field
the letters type and Fn turns F X Z C into arrows that move the cursor; and
Fn's other keys (Delete, Home and End, the pages, F1 to F10, brightness). On
a computer the PC's own arrows and Shift do the same. Settings › Help ›
Keyboard lesson has it again.

**Name and time zone.** The name is offered with the team in it
(`catalyst-5805`); it is typed as a network takes one (lower case, a hyphen
for a space) and becomes the handheld's hostname, sent with every DHCP
request so a router lists it by name, and shown in About. The time zone is
picked from a list by part of the world (Left and Right jump a region; Space
or / searches every zone the handheld has rules for, by city, zone or
region). Both are kept on `/data` (`/data/catalyst/hostname`, `timezone`, and
`localtime`, a link to the zone's rules that `/etc/localtime` points at) and
come back after a restart or an update; both are in Settings › Name & time,
with where the clock's time came from. The clock sets itself from the
network whenever DHCP gives an address with a router (`catalyst-time`, BusyBox's
`ntpd`, giving up after 25 s on a network with no way out, and asking at most
every six hours), then writes the RX8130 clock chip, which keeps the time
while the handheld is off and gives it back at the next start.

## Home, the glance page and the control centre

Home comes in two styles, chosen in Settings › Home › Home screen:

- **Grid**: tiles, six to a page, each with its app's status line.
- **Carousel**: one large card in the middle with its neighbours peeking in at
  either side. Left and Right turn it one app at a time, and it lands like a
  dial on its detent.

Settings › Home also arranges it:

- **Arrange apps**: Space makes an app a favourite (pinned first on Home,
  with a star), Left and Right move it earlier or later among the favourites
  or among the rest, Enter hides it or shows it again. Settings is never
  hidden: it is the way back. Home's focus stays on the same app however
  the tiles move.
- **Tiles per row**: three, or two larger ones (two always at the large text size).
- **Clock**: 24-hour or 12-hour, with or without seconds.
- **Island at rest**: what the glass island at the top shows when it has
  nothing to say: the robot (its name, or why there is none), the clock, or
  the battery. What it shows leaves the status line, so nothing is there twice.
- **Greeting**: "good morning · team 5805" in the island as Home appears.

The start animation is personal too: once the team is known (from the robot's
address) and a robot has linked, the line under the name reads
`team 5805 · atlas` instead of the version.

**Spotlight** is search from anywhere, as on a Mac. **Ctrl-Enter** brings
it up over any screen, an app, a text field or the terminal included (no
program in a terminal can tell Ctrl-Enter from Enter, so it takes nothing
from one; the control centre gives way to it); Space or / on Home do too,
as search's keys always have. It is a bar of glass that grows out of the
island: the island stretches into it as its glass materializes (its
refraction ramps up, never its opacity), and the screen behind is held
still and dims a little.

- **As you type**, from the first key, ranked: the apps (by other names too:
  "math" finds Calculator), every page and switch in Settings (opened at
  its row, a key said to be set or not), the Actions, notes (by what they
  say, too), files under /data, photos, git repositories, the SSH hosts kept
  in Connect, the robot's values (with the value), match logs, the event
  schedule (a match number such as "q31" or "qm 31", a team number, or
  "next"), sums ("12*7", "0x1f") and unit conversions ("3 in to mm", "12
  ft·lb in nm", "5 lb") with the Calculator's and Units' own engines; then,
  always last, search the web for it (in Web) and ask the assistant (which
  sends it there).
- **Ranked** the way a name is read: the whole name, its start, the start
  of a word in it (a capital starts one: "volts" finds BatteryVolts), its
  initials ("nt" is Net tools), anywhere in it, the other words it is known
  by, and for apps, settings and actions a close misspelling ("termnal").
  Then by kind (apps first, files last), then the shorter name. What was
  picked lately (kept in `/data/catalyst/spotlight-picks`) comes first among
  close matches, and with nothing typed the picks are offered.
- **Keys**: Up and Down move through the results; Enter opens one, growing
  out of its row, over the screen Spotlight came up on, so Esc from there
  comes back to it; Tab or → shows a preview where there is one (a file's or
  a note's first lines, a photo, a value as it is now, a match's alliances,
  a sum in every base, an amount in every unit, what an Action runs), and ←
  goes back; Fn-Backspace clears; Esc springs it back into the island. An
  Action opens the confirm page with the command exactly as it will run,
  and runs there, in place, on a yes.
- **Never in the way**: the index is read on a thread of its own at a lower
  priority, a provider at a time and again only when what it reads has
  changed (a folder's change time; files a folder at a time), so a key never
  waits on the storage. At its fullest (4,000 files, the most it holds, and
  every other kind) it holds about a megabyte, and a search takes 0.1 to
  0.3 ms on a desktop processor. It never opens over a lock screen, nor over
  first-boot setup.
- **Other apps add their own** results with `spotlight::register` and a
  small `Provider` trait (`apps/shell/src/spotlight/index.rs`): items read
  in the background, answers worked out from what is typed, how to open
  one, and a preview.

One step left of Home's first app is the **glance page** (负一屏): cards to be
read without opening anything, two to a page, the pages running further left.
The cards and their order are chosen in Settings › Home › Glance page:
this handheld (time, battery, memory, disk, address), the robot (battery
volts, health, loop time, motors, the last match), the next match (its
alliance, when to queue, partners and opponents), the last match (battery low
point and what stood out), a pinned value (`p` on any value in Tables pins
it), and a note (`/data/note.txt`, written in the editor). Enter on a card
opens what it is about, out of the card.

**A robot arriving.** When a robot links (the cable goes in and its tables
answer) while Home or the glance page is showing, the Robot app opens by
itself, out of its tile; if Home was turned to another page it turns back to
the tile first. Anywhere else (another app, the terminal, the editor, under
the control centre) the screen in front is left alone and the island says
`<name> linked`. A key pressed in that moment keeps the screen too. A link
that drops for under three seconds and returns is the same visit and opens
nothing; a robot restarting, or another one plugged in, counts as arriving
again.

**After a match**, the log of the match the robot has just played is pulled
within seconds of plugging in; once it has been read, its summary opens over
the Robot page (brownouts, battery low point, faults, hot motors). If a key
has been pressed meanwhile, the island says where to find it instead. Both
switch off in Settings › Robot. `.\scripts\run-sim.ps1 -Arrive 5` shows the
two together: no robot at first, then the demo one, back from a match.

The **control centre** is a sheet of glass that drops from the top over
whatever is showing: Wi-Fi, SSH, light or dark, the battery saver, Quiet
and Notifications (below), and brightness and volume side by side (Left and
Right set them; Enter on the volume mutes), with two actions along its foot,
Recents and Screenshot (R and S while it is down). Ctrl-Space brings it down from any screen, a terminal
included (so does the Opt key, if the keyboard reports one), and Up from the
top of Home pulls it down too. Esc, Ctrl-Space again, or Up from its top row
puts it away. The screen behind is held still while it is out, so the glass
is worked out once and moved as a picture.

## Recent apps

An app left is kept alive just as it was: its pages, its place in a list, a
terminal's session. The last six are kept, one card an app; an older one is
let go as a new one comes.

- **Ctrl-Tab** (or Recents in the control centre) brings up the **recent
  apps** over any screen, a terminal included: no program in a terminal can
  be sent Ctrl-Tab, so it takes nothing from one. The screen in front fades
  into the wallpaper as the cards rise in: a tonal card for each app with the
  picture it last showed, the chosen one in the middle in the focus ring, the
  others sitting back beside it.
- The app before the one in front is offered first, so **Ctrl-Tab, Enter**
  goes back and forth between two. Left and Right (or Tab, or Ctrl-Tab again)
  choose; **Enter** brings an app back growing out of its card (the card's
  picture melting into the app as it grows), in place of the one in front,
  which joins the recent apps; **Up** (or Backspace, the handheld's Del) lets
  one go, rising away as the others close up; Esc puts the cards away.
- An app **opened again from Home** comes back as it was too, as Android
  brings a task back, rather than as a new copy.
- Memory stays small: a card's picture is the panel at 0.425 (39 kB).

## Clipboard and quick capture

One clipboard for the whole handheld: every screen, the Terminal's programs
and shell scripts share it.

- **Copy and paste** are **Ctrl-C** and **Ctrl-V** in every text field, the
  editor, search and the Assistant. In a terminal Ctrl-C stays the
  interrupt and Ctrl-V the next key as it is, so there they are
  **Ctrl-Shift-C** and **Ctrl-Shift-V** (which work everywhere else too).
  Ctrl-Shift and a letter is the shell's to take: a program in a terminal
  is sent the same byte for it as for Ctrl and the letter, so it loses
  nothing, as with Ctrl-Tab and Ctrl-Enter. On the handheld's keyboard Shift
  counts for it while fresh (tapped or held just before), and for one
  Ctrl-letter: with Shift locked for capitals, Ctrl-C is still the
  interrupt.
- **What is copied**, with nothing chosen (there is no selection: the
  fields are one line, most with no cursor to move): the whole field being
  typed in; in the editor, the line the cursor is on (Ctrl-X cuts it); on a
  list, the value of the row in focus (a table's value whole, an address, a
  version); in Robot, its address; in the Calculator, the expression or the
  answer; in the Assistant, what is typed or its newest answer; in search,
  the answer in focus (a sum's, a conversion's, a value, a file's path) or
  what is typed. The island says what was copied. A paste goes in where the
  typing is: on one line in a field, as it is (lines and tabs) in the
  editor.
- **The Terminal**: Ctrl-Shift-C starts picking lines, on the last one the
  last command printed; ↑ ↓ move, Space marks the start of more, Enter
  copies them. A paste is typed in with its lines as Enter, control
  characters left out, and marked as a paste for programs that ask
  (bracketed paste). A program can set the clipboard with OSC 52 (tmux,
  vim, neovim); reading it back that way is refused, as xterm does.
- **History**: **Ctrl-Shift-H** from anywhere brings up the last twenty
  clips (and up to twenty pinned) in a sheet of glass grown out of the
  island, as search is; it comes down as far as the foot of the screen
  behind, above its hint line. Enter pastes one into the field in front,
  or only copies it where nothing takes text; Tab shows all of it; `p`
  pins; `d` removes (a pinned one on a second `d`). It is kept in
  `/data/catalyst/clipboard.json`, readable by root alone, written through
  a file beside it on a thread of its own; the clips besides the pinned
  ones hold 256 kB at most, so a few big copies let the oldest go.
- **Secrets** (`catalyst-clip set --secret`, or an app copying a password)
  are never written anywhere, never join the history and are never handed
  to a script; they clear themselves after 30 seconds, and at once when
  the handheld locks. The history shows one as dots with its seconds left.
- **The lock**: nothing of the clipboard shows on the lock screen. Both
  sheets go the moment it locks (before the lock screen has come down),
  the island stops saying what was copied, and no key on the lock screen
  reaches them or pastes into the passcode.
- **`catalyst-clip`** for scripts: `get` (or `get 3`, the third in the
  history), `set` (words, or what comes in), `set --secret`, `history`,
  `clear`. It talks to the shell over a socket only root can open.
- **For other apps**: `crate::clipboard::copy(text, Sensitivity::Normal)`
  or `Sensitivity::Secret` (`userland/apps/shell/src/clipboard/mod.rs`);
  `copy_as` names what was copied ("password copied · clears in 30 s").

**Quick capture**: **Ctrl-Shift-N** from anywhere, the Terminal and
full-screen pages included (never under the lock), brings up a sheet to
type into; Enter puts it where it belongs:

- **a note** by default (in Notes, stamped as a new note is);
- **a reminder** when it starts with "remind" or says a time ("swap battery
  in 10 min", "before Q42 charge the spare"), read by Reminders' own quick
  add; the sheet shows which, and when, as it is typed, and Tab switches;
- **a photo**: Ctrl-P opens the camera out of the sheet; Enter (or Ctrl-P)
  takes it into Photos and the camera gives way at once;
- held Alt dictates into it; Ctrl-V pastes the clipboard into it.

The island then says where it went, and the screen in front stays as it
was; Ctrl-Enter in the sheet saves and opens it there instead (outside the
sheet Ctrl-Enter is search, as from anywhere). Esc keeps what was typed for
next time. Each sheet's key over the other turns one into the other, and
Ctrl-Tab, Ctrl-Space and Ctrl-Backspace put either away for what they
bring. `catalyst-shell --clip-shots <dir>` renders all of it in both looks
at each text size, dark and light (`shots/clipboard/`).

## Screenshots

Screenshot in the control centre (or S while it is down) saves the screen
beneath the sheet, not the sheet: a flash, and the island says when it is
saved. Each is saved twice, as PNG: at the panel's own size, pixel for pixel,
and at twice that, for looking at on a phone or putting in a document.
They go in `/data/screenshots` on the handheld (Files opens onto `/data`), or
`screenshots` beside the settings on a computer. Saving is done on a thread
of its own, so no frame waits for it.

## Standby and power saving

After a while with no key, the screen **dims** (eight seconds before it would
go off), then goes **off**: the backlight fades down and out, and nothing more
is drawn or sent to the panel. **Any key wakes it**, and is spent doing so (it
does not also open or move something); a robot plugged in wakes it too.
Settings › Display:

- **Screen off after**: 30 seconds, 1 minute (the default), 2, 5, or never.
- **Processor**: *balanced* (fast when there is work, slow when not:
  `schedutil` or `ondemand`), *power saving* (`conservative`, which leaves
  background work at nice above 0 out of its load, or `powersave`), or
  *performance*. While the screen is off the processor runs at its slowest
  (`powersave`), whatever is chosen. Whatever is chosen, it is at full speed
  from a key's first frame to the end of the motion it begins (see *The
  processor's pace*). The kernel's own governors, so only on the handheld.

A screen with something to watch keeps it awake while it shows (the hook is
`Screen::keeps_awake`): an app's program running in a terminal, and the login
shell while what runs in it is printing (a build, a log being followed), for
a minute after it last printed. On a computer, with no backlight to dim, the
picture itself dims. Where there is a motion sensor, picking the handheld up
wakes it for a look and laying it face down puts it out (see *Level, Compass
and the motion sensor*).

**What standby switches off.** The CM0's chip has no suspend-to-RAM, so
standby means switching off everything that can be. Once the screen is off
and dark (and, half an hour on, deep standby goes further: see below):

- the panel itself sleeps: the framebuffer is blanked, and a patch to
  M5Stack's panel driver sends the ST7789 display-off and sleep-in (enabling
  it again runs its whole init sequence, as at boot);
- the shell stops keeping a frame beat and looks in every two seconds (four
  times a second with the screen on); a key ends the wait at once, and so
  does a lift: the motion sensor's thread wakes the main loop through an
  eventfd (`platform::wake`);
- after ten minutes Wi-Fi goes off (the choice to have it is kept, and it
  comes back with the screen), unless an update is downloading or someone is
  logged in over SSH. Settings › Battery › Wi-Fi in standby turns this off.

Some savings run all the time. The Ethernet chip (an SR9900A, driven by
r8152) and the USB hub suspend whenever they are idle. M5Stack's community
measured that as the largest draw after the screen: about 90 mA. The driver
wakes on a cable or a packet. ifplugd reads the link from the interface's
own flags (`-m iff`), so it never wakes the chip to ask, and hears of a
link coming or going from the kernel (`-M`, netlink), so its own poll is a
backstop every 30 s (it was every 2 s). The speaker amplifier is held off
from the first instant (`gpio=24=op,dl`). Wi-Fi's own power save is on,
which is brcmfmac's default (`CONFIG_CFG80211_DEFAULT_PS`).

**What wakes, idle.** Counted in the emulator with `scripts/vm-wakeups.py`
(a team's robot set but not there, as off the field): the shell's threads
that look in on something wait out each round in one sleep, ended at once
when they are stopped (`deep::Nap`), where they slept in steps of 100 or
200 ms to see whether they had been: the robot's logs (every 15 s), the
event schedule (every 10 s), the agent page (every 3 s). The robot's link
tries again after a second, then every three once nothing has answered for
a while, in one wait each. The kernel's memory compaction ahead of need is
off (`vm.compaction_proactiveness=0`: kcompactd woke twice a second, for
huge pages this kernel does not have).

| The shell, in the emulator (0.5.6, then this) | Wakeups | Processor |
|---|---|---|
| Screen on, Home, nothing moving | 20.8/s → 5.4/s | 23.3 → 13.7 ms/s |
| Screen off (standby) | 21.0/s → 1.3/s | 15.8 → 3.2 ms/s |
| Deep standby (the whole machine) | 34.7/s → 29.2/s | the shell: 0.1 → 0.06 ms/s |

Emulated time is not the handheld's: the processor figures compare one
build with the other, not milliseconds on the device. With the screen on
the main loop still looks in four times a second (4.7/s of the 5.4).

## Deep standby

After half an hour with no key (Settings › Battery › Deep standby: 10
minutes, 30, an hour, or never), with the screen already off, the handheld
goes as near off as it can while a key can still wake it. It is not off:
the CM0 has no suspend-to-RAM and its cores cannot be taken offline, the
board has no power-management chip, the clock chip's alarm line is not
wired, and only the slide switch cuts the power. So deep standby is
everything a key does not need, switched off, in this order, each undone in
the reverse order on waking (`deep.rs`, and `catalyst-power deep on|off`):

1. **Polling stops.** The robot's link is let go (its client otherwise
   tries ten times a second with no robot there), and every thread that
   looks in on something (the robot's logs, the event schedule, an open
   Wi-Fi, agent or setup page) waits on a condition variable, with no
   wakeups at all. Update checks and the weather wait for the next look,
   as nothing ticks.
2. **The motion sensor stops watching**: no lift to wake. Its interrupt is
   not usable here, and polling it would spend what deep standby saves.
3. **The keyboard's three lights go out**, and come back as they were (a
   modifier pressed meanwhile stands).
4. **`catalyst-power deep on`**, on a thread of its own: Wi-Fi stopped and
   its driver unloaded (if it was on), any other radio blocked (Bluetooth
   is off from boot, `disable-bt`), the USB host stopped by unbinding dwc2
   so the hub and the Ethernet chip go quiet (not while a USB mode has the
   handheld as a computer's device), the Grove and HAT 5 V outputs off, and
   the red light dark. What it switched off is noted in `/run/catalyst-deep`
   and `deep off` brings back just that; a shell that starts and finds the
   note (the last one stopped while deep) runs `deep off` itself.
5. **The shell waits a minute at a time** for a key, with a second of timer
   slack so the kernel can fold that wakeup in with another.

Standby has already put the panel to sleep, the backlight out and the
processor at its lowest speed (`powersave`).

**Waking.** Any key on the handheld's keyboard wakes it, and is spent:
neither it nor its repeats while held reach an app. The screen comes on at
once; Wi-Fi comes back in the background over a few seconds. The island
says how long it slept and what it drew on average ("slept 7 h 12 m · about
0.68 W"), from the BQ27220's readings taken once a minute while it slept,
weighted by time, or from the charge it lost when there were too few; on
the charger it says so instead. Settings › Battery › Last sleep keeps the
last one, and Settings › Battery › Deep standby (Enter) gives the measured
draw in place of the estimate once there is one.

What deep standby cannot do: wake by itself (for a robot, a message, or the
time to queue for a match: the schedule is not watched meanwhile), or wake
on a USB keyboard, a robot or computer plugged in, a lift, or a network
packet: only the keyboard is watched. So it is not entered
while a robot is linked, a computer has the handheld as its device, someone
is logged in over SSH, an update is being checked, downloaded or installed,
a Clock timer is running, or a screenshot is being saved; and anything that
keeps the screen awake keeps it out too. Low-battery care still runs once a
minute: at 5% the screen wakes to count down and turn off cleanly.
Tailscale is left as it was set (with Wi-Fi off it has no network anyway).

**The reminder.** Twelve hours in, or at 10%, on battery, the red light
blinks once a minute for 150 ms: still on, slide the switch off. The
kernel's LED timer trigger blinks it, so nothing wakes for it; at a few mA
for a quarter of a percent of the time it costs well under 0.1 mW. On the
estimates below a full battery lasts 6.5 to 11 hours in deep standby, so
the 10% blink, with something like 40 to 60 minutes left, is the one most
will see.

**What it draws.** Estimates, apart from the first line, until deep
standby is measured on the handheld (the island and the Battery page give
the measured figure after the first one):

| State | Draw | A full battery (about 6.5 Wh) |
|---|---|---|
| Awake, screen on, idle | about 2 W (measured) | about 3 h |
| Standby, screen off | 0.8–1.2 W (estimate) | 5–8 h |
| Deep standby | 0.6–1 W (estimate) | 6.5–11 h |
| Turned off by software (halted) | 0.3–0.5 W (estimate) | 13–20 h, and it needs the switch to start again |
| The switch off | 10–60 µA (estimate) | months |

What deep standby still draws is mostly the processor idling (it has no
suspend), its memory, and the 5 V boost converter feeding the board. For
days, slide the switch off.

### Music standby

Music keeps deep standby away, since it would cut the sound off, but not
the rest of it. Half a minute after the screen goes dark with music
playing (Music tells `nowplaying`), the same steps are taken with the sound
left alone (`catalyst-power deep on keep-radios [keep-wifi] [keep-usb]`):

- **off:** the USB host (dwc2 unbound: the hub and the Ethernet chip; not
  while a computer has the handheld as its device, nor while USB headphones
  are what plays), the Grove and HAT 5 V
  outputs, the keyboard's lights and the red light, the motion sensor's
  polling, and the shell's own polling (the robot's link let go, its
  threads parked); the shell looks in once a minute, with a second of timer
  slack, and draws nothing;
- **Wi-Fi** stays while what plays next needs the network, and goes once it
  does not (the queue ahead downloaded, or the library): Music says so
  through `nowplaying::on_needs_network`, asked once a minute. Streaming
  again with Wi-Fi off, music standby steps out (the screen stays dark) and
  back in with it;
- **kept:** I2S, the ES8389 and the speaker's amplifier (they belong to
  what plays), and the radios: Bluetooth headphones stay connected;
- **the processor** stays at its slowest (`powersave`, 600 MHz), which
  decodes with room to spare: Opus at YouTube's 160 kb/s took 0.15% of one
  core of a Ryzen 7 9800X3D (ffmpeg's own decoder, resampled to 48 kHz
  16-bit as Music plays it; AAC 0.06%), which on the A53 at 600 MHz comes to
  something like 5 to 10% of one of its four cores (an estimate: 35 to 60
  times slower per core).

The music keys work without waking it: Fn + Q, W, E (play or pause,
previous, next) and Fn + A, S, D (mute, quieter, louder). Any other key
wakes it with every step undone in the reverse order, and nothing is said
(the lock screen shows what plays). Once the music has stopped for as long
as the screen takes to go off, it moves on: to deep standby in place if
its wait is over (the time listened counts: Wi-Fi and the radios go, and
nothing else is taken twice), or back to plain standby, from which deep
standby comes when its time does. A robot linked, an update under way, a
Clock timer running or a screenshot being saved keeps it out, as it does
deep standby (and SSH, if Wi-Fi would go); so does music streaming over a
cable, since the Ethernet adapter is on the USB host it stops.

## StandBy and the lock screen

**StandBy.** On the charger and left alone, the screen dims as ever, and
where it would go off a StandBy face comes up instead; set down on the
charger with the screen off (or in deep standby, within the minute), it
comes up at once. Seven faces, designed for this panel in the spirit of
Bezel's standby scapes (`faces.rs`): a large clock (digits, a Braun-style
dial with a second hand stepping into each second, or a dot matrix), the
song playing, the time with the charge and when it will be full, the team's next match and
those after it, the weather and the next hours, photos from the album, and
a little of everything. ↑↓ turn the faces (the page spring, rubber-banding
at either end, the page dots tucking away 2.5 s after the last key), ←→
their style (or the photo); any other key leaves, and is spent doing so.
Nothing blinks: the time's changed digits roll into place, the charge ring
glides. From 10 pm to 7 am (by the clock: the board has no light sensor)
every face turns a deep red monochrome and the backlight comes down to 40%
of its brightness, over three seconds. Everything drifts a few pixels on a
slow path against burn-in. While it shows, frames come at 30 a second at
most and only while something moves, a face is drawn again only when what
it shows changes, the processor is at its saving pace, and only the panel's
changed rows are sent. Off the charger it goes dark as the screen would
have, and deep standby's wait runs from then; on the charger the screen is
never dark, so deep standby never begins. Settings › StandBy switches it
off, or night, and shows it now (off the charger too).

**The lock screen.** None by default: a key wakes the handheld straight to
where it was. With a passcode (Settings › Lock screen: digits, or a word of
up to 24 letters, digits and signs), the handheld starts locked, and locks
whenever the screen has gone off or StandBy has come; the next wake shows
the lock screen. It takes every key before anything else in the shell can
(the recent apps, the control centre, Spotlight, every shortcut), nothing
beneath it is drawn, no app is handed the panel, and Show key presses
leaves passcodes out. A wrong passcode shakes the field; from the fifth in
a row each try waits longer (30 s, 1 min, 5, 15, then an hour), across
restarts too. Its look is the user's own: Settings › Lock screen ›
Customise is the lock screen itself, live, with the clock (centre, stacked,
dots), its colour, and what shows with it (the date, the charge, the next
match, notifications, the next reminder). Notifications not yet seen show
on it, newest first, as many as fit (stacked just above the field, or under
a live activity's card): their words only if Settings › Lock screen ›
Notices on it says so, else each says only its app and when. Fn-F and Fn-X
pick one, and once the passcode is typed it opens; what came while it was
locked is said in the island as it opens.

**Locking by hand.** Hold Tab for 0.6 s, anywhere (the Terminal and text
fields too): from 0.15 s a ring fills around the island, and let go before
it closes it draws back and nothing happens. A tap is still Tab, given when
the key comes up; a held Tab's repeats are not Tab; Ctrl-Tab is still the
recent apps. With a passcode the handheld locks. Without one the lock screen
comes down over the screen all the same, its parts rising into place, and
any key lifts it back to where you were (that key is spent doing so).
Holding Tab on the lock screen does nothing more. External apps that take
the keyboard for themselves keep Tab.

**Live activities.** What is going on now, in the island, on the lock
screen and in StandBy (`liveactivity.rs`): the song playing in Music, Clock's
timers (and the stopwatch while it runs), the team's next match (a countdown
to queueing, then "queue now", in its alliance's colour), a reminder due in
the next 15 minutes, downloads (the update, the catalogue's installs, and
anything else that says it is working), the Assistant thinking or the
on-device model loading, Claude working in a laptop session (in the signal
colour while it waits on an answer), and the robot while it is enabled. The most
important one fills the island; a second sits beside it in a glass bubble
of its own. When one changes (a new song, a timer's last minute, "queue
now", a download done) the island opens to show it for 3.5 s. The lock
screen shows two cards, most important first, and says how many more there
are. Music's keys (Fn + Q, W, E) play or pause and skip, on the lock screen
too, without unlocking. On the charger StandBy turns to its Now playing face
by itself while a song plays, and back when it stops. Activities are worked
out once a second and only while the screen is on: none keeps the screen
on or wakes it, and with the screen off they cost nothing.

**The lock screen's layout.** With live activities or notifications, the
time sits small along the top, the date at its right and one row of chips
(the charge, the match, how many notifications) under the date; the cards
and notifications begin below whichever of the time and the chips reaches
lower. Nothing on it ever meets anything else: a test lays it out charging
or not, with no activity to three, no notification to four, words shown or
not, in every face, text size and tone, with and without the field, and
checks every two things drawn stand at least 2 px apart.

The passcode is kept only as an Argon2id hash (19 MiB, two passes, a random
salt) in `/data/catalyst/passcode`, readable by root alone. It is checked on
a thread of its own; it is timed as it is made, and a handheld that took
longer than 260 ms makes it again at the largest lower cost that fits, so
unlocking stays under about 300 ms. It keeps out someone at
the keys; it does not cover SSH, the setup page a computer opens, or the
card itself. Forgotten, it comes off with `rm /data/catalyst/passcode` over
SSH, or from the card on a Linux computer. `catalyst-shell --passcode-bench`
says what a check takes on the handheld.

## Notifications

What the handheld's apps and the system have to tell, kept until seen and
put away (`notify.rs`). Each has its app and the app's symbol, a title,
what it says, when, and where it leads, if anywhere:

- a reminder come due (to the reminder), a Clock timer run out;
- a download done or failed: songs saved in Music, an app installed (or
  not) from the catalogue, an update available, ready or installed;
- the robot linked, a match's summary ready in Logs (when it could not be
  shown at once), a brownout seen live;
- queueing for the next match, five minutes ahead and when it is time;
- the Assistant's answer, when it took ten seconds or more to write;
- the battery's warnings (20%, 10%, the saver switched on).

What the island says for a moment and is gone (a volume, brightness, a
screenshot saved, an app's own word) stays that way. A notification is
said in the island as it comes (with the screen off, Fn blinks until it
wakes), then kept: at rest the island's dot turns the signal colour with
how many are new at its end. One from the app in front is not said (the app
shows it) and counts as seen. A newer one of the same kind takes an older
one's place (the robot linked again, an update a stage further). At most
50 are kept, newest first, in `/data/catalyst/notifications.json`, written
on a thread of its own as they change: they survive a restart. Nothing
polls: each is posted by the event it tells of, from whichever thread that
happens on, and the shell takes it in on its next turn.

**The notification centre** is the control centre's sheet turned to them:
Ctrl-Backspace brings it down from any screen (with Ctrl-Space, Ctrl-Tab and
Ctrl-Enter, Ctrl and each of the keyboard's four wide keys brings something
down; a terminal is sent Backspace for it, so no program loses a key), and
Notifications on the control centre (or N) turns to it. Opened, they are
seen (each new one keeps its dot while it shows). By app, the app with the
newest first, an app with more than one under its heading; Enter goes where
one leads and puts it away, Fn-Backspace puts one away, Clear all is at the
foot, Ctrl-Space turns back to the switches, and Esc, Up from the top or
Ctrl-Backspace again put it away. The list fades out under its edges as it
moves.

**Quiet** (do not disturb, on the control centre): they still come and are
kept and counted, but the island says nothing and the lights stay dark. A
reminder come due, a timer run out and queue now break through: each was
asked for at a time, or costs a match if missed.

## Battery

Settings › Battery has:

- **The charge**, large, beside a chart of the last 24 hours (a point every
  five minutes, a week kept in `battery-history` on /data).
- **How it stands**: "on battery · 4 h 38 m left", or "charging · full in
  40 m".
- **The draw**, in mA and W, from the BQ27220 fuel gauge.
- **The battery itself**: its health (what it holds now as a share of new),
  its charge cycles, temperature and voltage.

Its choices:

- **Battery saver**: 30 frames a second instead of 40, the wallpaper held
  still, and the processor capped at 800 MHz and slow to climb (the kernel's
  `conservative`), with background work never climbing it at all. Motion
  still gets the clock at once, up to that cap. It is a switch in the
  control centre too, and comes on by
  itself at 20% (**On by itself at 20%**), going off again on the charger
  unless you switched it on yourself.
- **Turn off at 5%**: warnings at 15% and at 10%, once each time on battery.
  The island says it and the keyboard's lights blink for a few seconds. At
  5%, held for three readings, a card counts ten seconds down and the
  handheld turns off cleanly, so the card is never cut off half-written.
  Plugging in keeps it on, and Esc puts it off until 2%. Slide the switch off
  afterwards: a software power-off leaves the switch to cut the power.
- **Wi-Fi in standby**: off after ten minutes with the screen off, or left on.
- **Deep standby**: after 10 minutes with no key, 30 (the default), an
  hour, or never; ←→ choose, and Enter says what it does and what it draws
  (see *Deep standby*). Beneath the battery's own figures, **Last sleep**
  gives the last one's length and average draw.
- **Red light**: quiet (dark, blinking only if the kernel panics) or card
  activity, as the CM0 does by default.

**Lower voltage** (Developer options) runs the processor's core a step
lower: `over_voltage=-1` (−25 mV at full speed) and `over_voltage_min=-2`
(−50 mV when idle, where there is the most to spare). The lines go into
config.txt above the system block, so they hold whichever system starts and
updates keep them. Enter on it says what it does and offers *Restart and try
it*: `catalyst-power undervolt try` sets the lines and restarts cleanly.

It is tried before it is kept. The first start with it counts. Once the shell
has run on it for five minutes, `catalyst-power` confirms it. While it is
tried, the hardware watchdog is fed, so a processor that hangs on the lower
voltage is restarted within 15 seconds. (Not on a start that is an update
being tried, where catalyst-update holds the watchdog.) If a start finds it
tried but never confirmed (that start crashed, hung or was switched off), it
takes the lines out again and restarts, and the island says it did not
hold.

The row then says what the firmware actually gave the core, as read from
its mailbox (`/dev/vcio`, as vcgencmd does): *on · 1.175 V*, or *on · not
taken* if the ceiling did not come down. It is judged against the ceiling
read on a start without it, or 1.2 V. Kept, the island says the same.

## The keyboard's lights

The Shift, Fn and Sym lights hang off the M5IOE1, which blinks them by
itself, so a blink costs the processor nothing. The keyboard driver uses them
to show a modifier's state: on while held, a slow blink for one key, fast
while locked. The shell borrows them for two things and gives them back. If
a modifier changes meanwhile, the keyboard's state stands.

- **A notice**: a notification came while the screen was off (an update
  ready, songs saved), and Quiet is off. Fn blinks slowly until the screen
  wakes.
- **A warning**: a battery warning, the pit timer moving to its next phase,
  queueing for the next match (five minutes ahead, then when it is time,
  from FRC Nexus). All three blink fast for eight seconds, then stop.

## The panel, without tearing

Anything moving on the panel used to tear on a diagonal. The ST7789 is a
170 × 320 panel, upright. M5Stack's set-up turns it on its side in the
controller (MADCTL `0xA0`: rows and columns exchanged), so the panel
refreshes its gate lines across the picture's columns while frames arrive
over SPI row by row. Every frame meets the refresh part-way and splits along
a slope. No sync can fix that on its own: the frame and the scan run
crosswise.

Developer options › **Tear-free panel** drives it the panel's own way:

- **Upright.** The `cardputerzero-portrait` overlay, applied after M5Stack's,
  gives the panel its own init sequence. That is
  `cardputerzero,st7789v_portrait.bin`, made from M5Stack's by
  `scripts/panel-portrait-blob.py`, with MADCTL `0x00` and FRCTRL2 `0x10`
  (59.9 refreshes a second, just under the shell's 60 frames, where the
  panel's own 61.8 showed one frame in 33 twice). It also gives a framebuffer of 170 × 320 on the 170 of the
  controller's 240 columns that the glass shows: the same pixels as
  M5Stack's landscape mode, one for one. The shell turns its 320 × 170
  picture a quarter as it sends it, and sends only the columns that changed
  (now a run of the panel's rows).
- **Timed from the scan.** The panel's tearing-effect line is wired: the
  panel's connector JP2 pin 7, net `G5_LCD_TE`, through R69 (0 Ω) to the
  CM0's pin 85, GPIO5 (schematic V0.6.1, sheets 7, 5 and the pin table on
  1). M5Stack left `te-gpios` commented out and its code switched off;
  patch 0003 switches it on. Its interrupt stays on while the panel is on,
  and each rising edge (the scan leaving the last row) only notes the time:
  that gives the scan's phase, and between two edges its speed (16.7 ms a
  refresh, 50.6 µs a row over 320 rows and 10 of porch).
- **Never crossed.** A frame is 108,800 bytes (320 × 170 at 16 bits): at
  62.5 MHz (patch 0007) about 44 µs a row, a little faster than the scan.
  Each flush lands its first row a time *d* after the scan has passed that
  row, with every row of the band written after this refresh's scan has
  read it and before the next one's does: this refresh shows the old rows,
  the next the new ones whole. Over the band *d* changes by rows × (the
  write's row time − the scan's), about 2 ms over a whole frame, so the
  window is most of the period: all but about 3.3 ms of 16.7, margins
  included (0.3 ms behind this refresh's scan, 1 ms ahead of the next, as a
  write held up on its way only falls back). Most flushes go at once; the
  rest wait a few milliseconds at most. The pixels' bytes are swapped before
  the wait, so the wait ends where the first pixel goes out, and the time a
  row takes is measured on the wire (patch 0008).

The first version of this mode tore all the same and looked worse. Each
flush enabled the interrupt, waited for one edge and disabled it again. The
BCM2835's GPIO interrupts have no disable of their own, so the kernel
disabled them lazily: an edge that came while "disabled" was kept, and
replayed the moment the interrupt was enabled. The wait returned at once,
anywhere in the scan. To lead the scan from the blank, it had also slowed
the panel to 40 refreshes a second, which made motion look rougher. Now the
interrupt is disabled for real (`IRQ_DISABLE_UNLAZY`) and the panel keeps
its own 60.

The second version tore once the link reached 62.5 MHz. It had been written
for a link slower than the scan, so a band followed it; faster, a whole frame
led instead, from the blank. It waited almost a refresh for it, then spent
its 10 rows of porch, and more, swapping its bytes before the first one went
out: the write set off behind the scan, caught it up 60 or so rows down and
tore there, every frame. Patch 0008 has one rule for either speed (above).

`/sys/bus/spi/devices/spi0.0/tearing_effect` says how it is doing:
`state=in-step period_ns=… write_ps=… at_once=… waited=… unsynced=…`. The
Tear-free panel row reads it: *on · in step*, *on · timing* while it times
the first edges, or *on · no sync* if the line never moves. After three
flushes with no edge, flushes go out as before until the panel is next
switched on.

Without the overlay, nothing changes: the driver uses the tearing-effect
line only where the Device Tree gives `te-gpios`. Everything this mode needs
comes with an update (the overlay in the system's slot folder, the driver
and the init sequence in its root filesystem). Only the trial's one
`dtoverlay=` line goes into config.txt, written on the handheld above the
system block, which updates keep as it is.

It is tried before it is kept (`catalyst-power panel`). Switched on, the
handheld restarts into it, and that start asks: *Keep the tear-free panel?*
Enter keeps it. With no answer in 15 seconds (or Esc), the panel goes back
as it was and the handheld restarts. A picture that came up turned,
mirrored or not at all needs nobody to read it: waiting is enough. A start
that finds it tried and never answered (a crash, the power cut) undoes it
too. `scripts/test-catalyst-power.sh` checks both trials.

Not yet checked on a CardputerZero: that the picture comes up upright. The
quarter turn is worked out from M5Stack's `0xA0`: picture pixel (x, y) on
the controller's column 35 + y and gate line 319 − x. Under `0x00`, row
`py` of the framebuffer must be the picture's column 319 − py, which is a
turn counter-clockwise. If the handheld shows it upside down or mirrored,
`CATALYST_PANEL_TURN` (`counter`, `clockwise`, `transpose`,
`antitranspose`) tries the others without a rebuild: every one still sends
in the panel's own order. `Turn::FOR_THE_PANEL` in `platform.rs` then takes
the one that is right. Also unchecked: that TE pulses on GPIO5 (the kernel
says "Timeout waiting for TE signal" once if not), and how a frame now
looks in motion. Apps that draw for themselves get the upright 170 × 320
framebuffer in this mode.

## Looks

Settings › Appearance and Settings › Text, every choice remembered:

- **Theme**: *Catalyst*, the look of first-boot setup (the brand's warm
  ground, crimson by default, capsule rows, a white focus ring, names in Sans
  and values in mono), or *Bezel*, the look of Bezel's wall panels: cool
  neutral greys with no brand glow, every name lowercase in the mono voice,
  each tile's reading large in the display voice with its name small above
  it, squarer tonal rows with their values in Sans, lowercase headings, and
  one orange signal. Choosing a theme brings its own wallpaper and colour.
- **Mode**: dark or light; light mode is its own design, not an inversion.
- **Accent**: five named colours, or **your own colour**: a hue slider all
  round the wheel, every 5° (72 hues). Each is a full Bezel palette, grown
  from its seed by Detent's generator as the named ones are
  (`scripts/grow-hues.mjs`), and every pair of colours in it passes Bezel's
  contrast checks. A fault always reads red: under a blue or green accent
  it is a fixed red (Material's own in light mode), never the accent.
- **Wallpaper**: Catalyst (the brand's glow), Glow, Aurora, Deep or Plain,
  drawn once per palette and larger than the panel.
- **Corners**: round, standard or square, kept concentric throughout.
- **Letters** and **letter width**: crisp, soft or round, and narrow, normal
  or wide, through Google Sans Flex's own axes (roundness and width), so the
  type changes shape rather than being stretched.
- **Text size** and the **calm version** (no transparency, no motion).

`catalyst-shell --looks shots/looks` renders eight of these side by side.

## Motion

Motion is Detent's, by Bezel's roles, and every piece of it is a spring that
starts from what is on screen:

- An app grows out of the tile it was opened from and shrinks back into it
  (`release`). Small, the window is the tile itself (its icon and name,
  scaled with it); the app takes it over by two thirds of the way, and
  closing, the app melts back into the tile's own picture, so the tile is
  what lands: nothing is swapped at the end. Press Esc while it opens and it
  turns round where it is, keeping its speed; press Enter while it closes
  and the same window returns.
- With keys, nothing carries the motion but the spring, so what moves under
  them runs a little past and comes back, on Material 3 Expressive's spatial
  springs (as Detent carries them): `m3-expressive-fast-spatial` (stiffness
  800, damping ratio 0.6) for small moves, `-default-spatial` (380, 0.8) for
  everyday ones, `-slow-spatial` (200, 0.8) for a whole page. The calm
  version damps every one critically, as Bezel's does.
- A page inside an app slides in from the right and back out (slow spatial:
  as long as Bezel's page turn, but it runs about 5 px past and settles back),
  and turns round the same way. Pushed while the page before it is still
  sliding in, that slide plays on beneath the new page rather than landing at
  once. Home's pages and the glance page turn on default spatial; the
  carousel turns on `detent`.
- Lists glide to where they are scrolled rather than jumping a row at a time
  (`hold`), with the focus ring heading for where the focused row will rest.
  A key pressed against the end of a list, the last app or the glance page
  makes it give a little and spring back: "no further", without a word.
- **The focus ring** glides to whatever is focused on fast spatial: about 2 px
  past a row, 10 px past a tile, settled within 0.4 s. Moving, it stretches
  along its way with its tail behind it, as Bezel's dock droplet does (0.04 ×
  speed, at most 13 px, never more than a third of its length), thinning a
  little across, and draws itself together as it lands; its size and corners
  follow on default spatial. Keys pressed quickly or held retarget it from
  where it is at the speed it has, so it never starts over. On Home it rides
  the strip of pages as they turn instead of chasing its tile, and it is
  drawn over every tile it crosses. Bezel itself lands changes made from keys
  at once; this bends that for the sake of flow, and the calm version
  restores it (no glide, no stretch).
- The control centre comes down on `release` and leaves on `smooth`; its
  switches' knobs slide (`tick`) and the brightness bar follows the keys.
- Home's tiles cascade into place when it first appears (`release`, spread
  over 0.28 s), and the island grows to carry a message, its words fading in
  once it is past halfway.
- **Pages rise in.** As any page arrives (sliding in, or inside an app's
  window as it grows), its title and then each row come up into place one
  after another, 35 ms apart, on `release`. The page is cut into blocks at
  rows where only wallpaper shows, so a block is a title, a row or a line of
  tiles, never half of one; only what the page drew moves, and the wallpaper
  stays put.
- **Focus lift.** The focused tile on Home lifts (`detent`), and so does the
  row under the focus ring in every list, following the ring as it glides:
  a touch larger and lighter, with a soft shadow, the row it leaves settling
  as the next one rises.
- **Press.** Enter answers as it lands: the focused row or tile takes a state
  layer and gives a pixel or two, and springs back (`settle`). On Home the
  tile is pressed in for 70 ms before its app grows out of it; any other key
  in that moment changes its mind.
- **Tiles that react.** A tile pulses once in the colour of what it now says
  when its news changes: a new warning on Health, a log arriving on Logs, a
  motor dropping out, the robot linking, a fault coming or going. Never for a
  live reading (volts, loop time, a countdown), which changes all the time.
- **Colour changes blend.** A new accent, mode, theme or wallpaper fades in
  over the old one rather than snapping.
- **Parallax and a living wallpaper.** The wallpaper moves a little as Home's
  pages turn, and drifts after a key the way the key pointed, and after a
  screen has come or gone the way it went, settling back still. It holds
  still while a screen is moving, so the transition's pictures stay good.

The calm version takes all of these out.

Springs are solved in closed form, so motion is the same at 20 frames a
second as at 60, and nothing moves while the screen is idle.

Even frames matter more than fast ones, so while anything moves, frames start
on a steady beat: 25 ms (40 a second) if the handheld holds it, else 33, 50 or
100 ms. One late frame is let go; a second soon after slows the beat, and it
only quickens again between animations. The processor is at full speed from
a key's first frame to the motion's end (*The processor's pace*), so the
beat is not slowed by a clock still climbing. `catalyst-shell --smooth` reports,
for each kind of motion (apps opening and closing, pages, the control centre,
a list scrolling, Home's pages, the glance page, the carousel), the first,
typical and worst gap between frames at the simulator's two speeds. At the
estimated device speed every one of them runs on the 25 ms beat, with at most
one late frame as a page slides; at the worse-than-device speed everything
holds an even 50 ms, but for one late frame as an app opens. A page rising in
is drawn afresh each frame until its rows have arrived (0.8 s), where before
it moved as a still picture; an app opening now comes to rest in 35 frames.
`catalyst-shell --motion shots/motion` renders every kind of motion as strips
of frames.

What a frame costs is mostly glass: `--bench` splits it, and before this was
measured the glass over a screen cost fifteen times the screen itself. The
glass pass now frosts only the patch around each group of glass, tabulates
the bezel's bend instead of working it out per pixel, and keeps a group whose
shapes and whose patch of the scene are unchanged, which is most frames. The
frost is worked at half the panel's resolution (frost is a wide blur, so a
quarter of the pixels carry all of it), with the three colour channels summed
in one integer and the vertical passes run along rows. A full frame fell from
0.70 ms to 0.31 ms, then to 0.21 ms, on the development PC (an estimated
14 ms, then 4 ms, of the handheld's processor); the glass over the island
alone, when what is under it changes, from 147 µs to 100 µs.

On the device, frames are written to the framebuffer file a changed band of
rows at a time, which the kernel sends to the panel at once. (Writing through
a memory map would be gathered and sent on a timer about twenty times a
second.) The panel takes 16-bit colour, so each frame is dithered on its way
there with a fixed 4 × 4 pattern: dark gradients (the ground, glows, frosted
glass) keep their smoothness instead of breaking into bands, and a still
picture does not shimmer. The kernel's text console is put in graphics mode
while the shell runs, so a kernel message cannot draw over it, and its own
keyboard handling is off, so keys meant for the shell cannot switch consoles.
The tests in `shell.rs`, `gfx.rs` and `control.rs` hold all of this:
turning round mid-flight without a jump, reopening from where a window is,
frame-rate independence, that an animation begun after an idle spell starts
from its beginning, a list gliding and giving at its end, the control centre
coming down over any screen, and a robot's arrival opening the Robot app from
Home and nowhere else.

## The processor's pace

The CM0's four cores share one clock, 600 to 1000 MHz in steps of 100, so
the only question is when it runs fast. The shell knows that exactly, and
sets it (`sched.rs`).

**At speed for motion.** Measured on the handheld (0.6.0), the clock sat at
600 MHz 97% of the time, scrolling included: 2539 s at 600 against 26 s at
1 GHz. schedutil sets it from the drawing thread's utilisation, which after
a rest is near nothing and takes about 74 ms to climb to where it asks for
the top; and a thread busy half of each 25 ms beat at 600 MHz never asks for
more than 600 at all. Now, from a key going down (before it is handled), or
the first frame of any motion on a lit screen, the clock's floor
(`scaling_min_freq`) is raised to its ceiling, and it comes down 50 ms after
the motion's last frame (that frame's rows reaching the panel). So the
drawing thread, the kernel's worker that sends the rows and the SPI transfer
all run at speed; the firmware's turbo raises the core clock the SPI is
divided from along with it. A thread of its own writes the floor, so the
drawing thread never waits on cpufreq's lock or the firmware's mailbox, and
the kernel switches the clock while the first frame is already being drawn.
Never with the screen dark; a dimming screen and StandBy's faces only for a
key; and a motion running on by itself for four seconds with no key lets it
go. The battery saver's 800 MHz ceiling stays the ceiling. `touch
/run/catalyst-noboost` switches it off, to compare.

Not uclamp: the kernel has no `CONFIG_UCLAMP_TASK` (a rebuild, with
M5Stack's modules rebuilt against it), a clamp on the drawing thread would
not cover the kernel's worker or the SPI, and it is dropped whenever the
thread sleeps between frames, so the clock would rise and fall every frame.
Not a lower rate limit: schedutil's (1.5 ms here) is not what holds it back.

`catalyst-shell --smooth` replays each motion's frames on a model of the
clock from rest (the kernel's rules, a switch assumed to land 1 ms after it
is asked for). At the estimated device speed, boosted, 8 of its 13 motions
hold the 25 ms beat; with schedutil alone 2 do, the rest dropping to 33 ms
(Flow to 50). Measured on a busy PC, so its figures compare the two, not the
handheld's own: those come from the handheld (below).

**Background work gives way.** Work off the drawing thread runs in a class:

| Class | Scheduling | For |
|---|---|---|
| Idle | SCHED_IDLE, nice 19, the card's idle class | the system update, the on-device model's download |
| Background | SCHED_BATCH, nice 19 | Spotlight's index, catalogue installs, the robot's logs |
| Batch | SCHED_BATCH, nice 10 (15 for the slow lookup) | Music's fetching and lookups, the offline assistant's log reading, llama-server |
| Poller | as it was, with timer slack | the event schedule |

SCHED_IDLE runs only where nothing else wants a processor (with four cores,
nearly always one) and gives way at once; SCHED_BATCH never preempts a frame
on waking. The shell's own background threads are BATCH, not IDLE, because
the drawing thread takes their locks too, and a lock held by a starved
thread would stall a frame. Each has timer slack (10 to 50 ms) so its
wakeups fold into others'; the drawing thread's own idle look has 10 ms of
it (100 ms with the screen dark), and none while it keeps the frame beat.

**The sound** is not raised further: catalyst-play runs at nice −10 under
the ordinary scheduler, waking once an ALSA period with 341 ms of buffer.
Real time would add nothing it needs, and would have schedutil run the
clock at the top whenever the decoder ran.

**The governors.** Awake, `schedutil` with the kernel's settings; power
saving and the battery saver, `conservative` with `ignore_nice_load`, so
background work never climbs the clock there; the screen dark (standby and
music standby), `powersave`, 600 MHz. `ondemand` would leave nice work out
too, but at nice 10 llama-server's answers would then come at 600 MHz.
Cores cannot be parked: the CM0's are started by spin table, which has no
way to stop one (`op_cpu_disable` says EOPNOTSUPP), and an idle core already
waits in WFI, there being no deeper idle state (no cpuidle driver).

**The kernel** needs nothing new for this. Kept as it is: HZ 250 (frame
timeouts are high-resolution timers; idle cores take no ticks, `NO_HZ_IDLE`;
the keyboard is interrupt-driven, so key latency does not depend on HZ);
no `NO_HZ_FULL` (it costs every kernel entry, for isolated cores this does
not have); no UCLAMP (above). `CONFIG_SCHED_DEBUG` is gone from 6.18.

**Interrupts.** The Wi-Fi's SDIO (mmc1) takes 6,000 to 9,000 interrupts a
second while downloading, spread evenly over the four cores: the BCM2835's
peripheral interrupt controller has no affinity, and the Pi kernel turns
its routing to the next core on every interrupt
(`bcm2836_arm_irqchip_spin_gpu_irq`). So it cannot be pinned to a core
from user space; keeping the shell off one would take a kernel change.

**TLS** asks for ChaCha20-Poly1305 first (`/etc/ssl/openssl.cnf`, written
by `post-build.sh`). The A53 has no AES instructions, so AES-GCM, OpenSSL's
first choice, runs in software; YouTube's, Google's video, Cloudflare's and
GitHub's servers all took AES-GCM from OpenSSL's default order and all take
ChaCha when it comes first (checked from a PC). curl (Music, updates),
Python (yt-dlp) and git follow it.

**Measuring it on the handheld.** `: > /run/catalyst-pacing` has the shell
add a line there for each motion as it settles: its frames, from the key
going down (the kernel's own time for it) to the first frame handed to the
panel, the gaps between frames, those that ran late, the clock as the
first began and as the last ended, and whether the boost was on.
`catalyst-shell --sched-bench clock` gives the boost's own delay (the floor
raised to the clock having changed) and a frame's cost at 600 and 1000 MHz;
`power`, from the fuel gauge, the draw at rest at each clock and drawing
without a pause, so what a frame costs in energy at each; `io`, a settings
save's and an uncached read's latency, quiet and behind a song being saved
or an update being written. `scripts/device-sched-check.sh` runs them, and
measures scenarios (rest, scrolling, page turns, music with the screen
dark, the model answering, the boost off and on) for the draw, the time at
each clock, the processor, interrupts and the frames.

## The processor's share: NEON

The per-pixel loops every frame runs through use the Cortex-A53's NEON, four
or eight pixels to an instruction (`crates/bezel/src/simd.rs`): the 16-bit
dithered pixels each changed row becomes on its way to the panel, a frame
blended into another or faded toward black (a look changing, a finished app
fading out, the screen dimming behind the control centre), and each row of a
screen scaled into a growing window. Each gives exactly the pixels the plain
code does, bit for bit, which the ARM build's tests check.

## Graphics: the GPU

The CM0's VideoCore IV draws the two things that cost the processor most per
pixel, every frame they move: the **glass** (refraction through the bezel,
frost, dispersion, the edge light and the shadow, for the island, the pager
and the control centre's sheet) and an **app's window growing** out of its
tile (the whole screen scaled into it with its shadow and rim). Everything
else (text, tiles, icons, the wallpaper) stays the processor's: there is little
of it per frame, and its glyphs are cached.

The panel hangs off SPI, which no GPU can scan out to, so what the GPU draws
is read back into the frame and sent like the rest. The shaders are the
processor's own glass and window code, line for line (`apps/shell/src/gpu.rs`),
in OpenGL ES 2 through Mesa's EGL with no window system.

It is automatic, and never a risk:

- Mesa is loaded when the shell starts (`dlopen`), not linked, so the shell
  starts and draws on the processor alone without it.
- At start the GPU draws a test frame of glass and a growing window, and the
  shell compares them with the processor's. Only if they agree (within a
  level or two of rounding) does the GPU draw; under emulation, through the
  image's own Mesa, they differ by 1.45 levels in 255 on average for glass
  (3 at most) and 0.57 for windows.
- Then it takes only the jobs it does faster. Both are timed on the same
  test frame (best of three): reading a frame back from a GPU has a fixed
  cost, so glass as small as the island may still be quicker on the
  processor, while a whole screen scaled into a window is the GPU's kind of
  work. The shell's log and Settings › About say what was chosen and why.
  Under emulation the software renderer is about 40 times slower, and the
  processor keeps both.
- A software renderer is never used in its place, and if the GPU's driver has
  not loaded yet when the shell starts, the shell looks again when its device
  (`/dev/dri/renderD128`) appears.
- Any error while drawing (its memory running out, say: the GPU's textures
  come from the kernel's contiguous pool, CMA, which the camera and the
  binner share) finishes that frame on the processor, with nothing of the
  GPU's half-drawn left in it. The GPU is let go (its context and textures
  back to the pool) and the processor draws for 30 s before the GPU is tried
  again, then 60 s after a second failure, doubling to half an hour, and
  back to 30 s once it has held for ten minutes. Each failure is logged
  once, never each frame. While the processor draws, nothing is read back
  from the GPU.
- Its textures are only those of the jobs it takes: the glass's (the scene
  and two frosts, 0.33 MB) only if glass is the GPU's job, a growing
  window's two pictures (0.43 MB) for 30 s after the last window grew, and
  Flow's atlases (2.9 MB) for a minute after Flow was last on screen.
  `catalyst-shell --about` gives what it holds now (`textures … mb`). The
  kernel reports the pool as `CmaTotal` and `CmaFree` in `/proc/meminfo`;
  the boot line asks for 128 MB of it (`cma=128M`, which a full-size photo
  needs: its raw frame and picture are 22 MB together; this kernel takes it
  over the Device Tree's `linux,cma` node, saying "Skipping dt
  linux,cma-default" as it boots).
- Memory: Mesa is loaded only once a GPU device is found, so without one, or
  with Graphics set to the processor, it costs nothing (the emulator's idle
  figures are unchanged). With it, the shell's share grows by the driver's.
  Under emulation the software renderer took the shell to 80 MB, which says
  little about the VideoCore's driver: that is to be measured on the device.
- Settings › Display › Graphics switches it off (*processor*); Settings ›
  About says which is drawing. `CATALYST_GPU=off` does the same from outside;
  `CATALYST_GPU=force` gives the GPU every job, quicker or not, and
  `CATALYST_GPU=software` allows Mesa's software renderer too, for testing.

**Why the processor draws most of the time.** Settings › Display ›
Graphics says what draws and why in a few words: *gpu · glass, windows*, or
*processor* with the reason (*faster here*, *no gpu found*, *gpu differs*,
*your choice*). Settings › About › version › Graphics has the timings that
decided it. The reasons it is usually the processor on this handheld:

- **The picture has to come back to the processor anyway.** The panel is on
  SPI, so every frame is sent by the processor's SPI controller from
  ordinary memory: 108,800 bytes at 16 bits, 17 to 21 ms of DMA per whole
  frame, during which the processor is free. A GPU frame means handing the
  GPU the 217,600-byte scene under the glass, waiting for it, and reading
  the result back out of uncached memory, every frame. That copying is
  processor time too. At this panel's size it is of the same order as the
  glass itself (about 4 ms of the handheld's processor for a whole frame of
  glass, estimated from the PC's timings), so the shell times both on a
  test frame and uses the GPU only for what it wins.
- **Nothing is drawn while nothing moves.** A still screen costs neither:
  no frame is made, and the panel keeps its own picture. When something
  moves, only the rows that changed are converted and sent.
- **The GPU costs power to wake** (its core and clock) and memory (Mesa's
  driver), so it is worth it only where it is clearly faster.

What only the handheld can say is which way its timing goes, and the
shell's memory with the VideoCore's driver loaded. `catalyst-shell --about`
prints the choice and the timings.

The boot configuration turns on the VideoCore's kernel driver
(`vc4-kms-v3d`, without HDMI or audio) with 32 MB of contiguous memory for it.
The panel is found by its size, so the second graphics device this brings does
not confuse it. `scripts/test-arm.sh` runs the GPU test through Mesa's
software renderer under emulation, which stands in for the VideoCore there.

## The robot in three dimensions

Only the Robot app's robot is in three dimensions; every other icon, page
and empty page is flat. The handheld renders nothing in 3D: it lays down
pictures rendered beforehand, posed and coloured by what the robot says
(`apps/shell/src/object3d.rs`, `robot3d.rs`).

The robot is **Numbers**, FRC 5805's, from the team website's own model
(`TomAs-1226/smblyrequired`, `public/models/robot.glb` and its manifest
`robot.json`); its name on the page is the robot's own
(`Robot/Identity/Name`). It stands on its stage at the left of the Robot
page:

- **Its mechanisms move as the robot's do.** The intake's carriage slides
  out and in (`/Catalyst/Deploy/LengthInches`, stowed at 5.0, out at 11.8)
  and the hood rises and falls (`/Catalyst/Hood/AngleDegrees`; until it is
  homed, at rest). Each is shown at the nearest step it was rendered at (the
  intake stowed or out, the hood at 11°, 25° and 40°) and moved between
  them on a spring, the two steps blended as it goes. The
  flywheel shines as it spins (`/Catalyst/Shooter/VelocityRPS`): bands of
  light run across it, quicker as it spins up. The swerve modules are not
  steered in the picture: at 112 pixels a module is a few pixels across, and
  each angle would be another set of views.
- **Each part shows what the robot says of it** (drivetrain, intake,
  hopper, shooter, flywheel, hood, bumpers, frame): running hot or warned
  about, it glows amber; in fault, red; at work, a faint ice. The bumpers
  take the alliance's red or blue (the accent until it is known). Disabled,
  the robot is dimmed; with no link, grey and faded. Which part is which
  comes from the subsystem's name a health check, a temperature or a
  current is published under: "Hood" the hood, "Deploy" and "Intake" the
  intake, "Conveyor" the hopper, "Feeder" and "Shooter" the shooter.
- **Around it**: its mode (disabled, auto, teleop, test, e-stopped) on a
  chip at the top, read from the Driver Station's control bits
  (`/FMSInfo/FMSControlData`, else Catalyst's own opmode), its link's round
  trip beside it, the battery large at the bottom (amber under 11.8 V, red
  under 11 V or browned out) and what needs attention beside the battery.
- **It turns slowly at rest**; when a part turns warm or faults it turns to
  show it, and when a mechanism moves it turns to show it three quarters on
  (a slide seen head-on hardly moves); it holds there six seconds and turns
  on. The calm version keeps it still: the picture changes, nothing moves.

**How it is made.** `tools/bake3d/numbers.sh` fetches the model and its
manifest from the website at a pinned commit, checked by their SHA-256
(5 MB, kept out of this repository), into `tools/bake3d/numbers/`. Then
`blender -b --factory-startup -P tools/bake3d/bake.py -- OUT robot`
(Blender 5.2, Cycles) renders it every 4° all the way round, under Bezel's
one light resting above and to the left (an area light fixed to the
camera), with soft shadows and ambient occlusion, in neutral greys that say
what a surface is rather than its colour, in each of its six poses (the
intake's two steps by the hood's three, posed as the website's own code
poses them). The CAD has no bumpers, so they are added at the size the
manifest gives; its polycarbonate is left out, as clear. Each view is kept
as planes: lightness, which parts take a tint, cover, shadow, and which
part each pixel is; colour is put on at run time, Numbers' anodised blue as
its own (`#0057b8`), the rest from the palette (dark, light, any accent,
your own colour). `pack.py` keeps the rest pose whole and every other pose
only where it differs from it: a patch of the 8-pixel tiles it changes, each
byte kept as its difference from what it is laid over, so what a tile kept
deflates to almost nothing. Two mechanisms moved are their two patches
together, then a patch of the tiles where they meet.
`tools/bake3d/previews.sh BAKED` packs a bake and runs `catalyst-shell
--objects shots/3d-preview` for the previews (`shots/3d-preview/index.html`).

**What it costs.** The pack is 2.5 MB in the program file, read in place:
Numbers alone, 1.1 MB of it the rest pose's 90 views and 1.4 MB the
patches for its other five poses (six whole turns would be about 6.6 MB).
Frames are decoded and coloured only when first wanted, into a cache of at
most 384 kB, the least recently used let go first: the Robot page turning
holds about 370 kB and decodes two or three frames a second; every other
page none. On the development PC a frame takes 230 µs to decode and colour
at rest and 300 µs posed (its patches laid over it), and 45 µs to draw
while it turns (two views blended): about twenty times that on the
handheld by the simulator's factor, which only the device can confirm.

### Your own robot in the Robot app

The Robot app shows Numbers until a team installs its own robot, made
from its CAD with one command (its mechanisms stay as the CAD has them:
posing them takes the steps Numbers' bake renders, `numbers()` in
`tools/bake3d/models.py`):

    tools/bake3d/robot.sh ROBOT.glb [robot.map] [robot3d.pack]

and copied to the handheld as `/data/catalyst/robot3d.pack` (with SSH
switched on: `scp robot3d.pack root@<handheld>:/data/catalyst/`).
The Robot app reads it the next time it opens; a newer file replaces it. No
system update is needed, and an update leaves it where it is.

1. **Export from Onshape.** Open the robot's **Assembly** tab (not a Part
   Studio), right-click the tab and choose **Export**. Either:
   - **GLTF** (best: every part keeps its name and colour). Tick **Export
     models oriented Y axis up**; leave **Export unique parts as individual
     files** and **Include hidden instances in export** unticked;
     **Resolution: Medium** (Coarse is enough for a 112-pixel picture);
     **Compress** off; **Options: Download**. Or
   - **STEP**: leave **Export models oriented Y axis up** and **Export unique
     parts as individual files** unticked; **Version**: use the latest;
     **Preprocessing: Remove small entities only (basic)**; units as they
     come; **Options: Download**. A STEP is read with gmsh, which `robot.sh`
     sets up in `tools/bake3d/.venv` the first time; screws and other parts
     too small to see are left out before it is meshed.
2. **Say which part is which.** Copy `tools/bake3d/robot.map` beside the
   model. Each line names a part of the robot (drivetrain, intake, elevator,
   shooter, bumpers, frame, or one of your own, such as climber) and globs
   matched against the CAD's names: `shooter = *shooter* *flywheel*`. A
   solid goes by the outermost assembly it sits in that a line matches (the
   robot's own top assembly passed over), else the next one in, down to its
   own name: a "Drive Pulley" in the Intake is the intake's. Where two lines
   match one name the first wins; what matches nothing is the frame. `hide =
   *screw* *washer* …` leaves fasteners out, matched against a solid's own
   name only; `turn = 90` turns the robot so its front (the intake side)
   faces the camera. Naming the subassemblies in Onshape after what they are
   (Swerve Module, Intake, Elevator) makes this a few lines.
3. **Run it.** `robot.sh` imports the model, leaves out what is too small to
   see (under 1.2% of the robot across) and whatever `hide` names, reduces
   the rest to about 250,000 triangles, renders it all the way round with
   its parts marked (90 views, as the shell's own robot), and packs it: about
   a minute and a half and 1 MB for a simple robot, longer for a large
   assembly. It prints how many solids went to each part: a part with none
   means a glob to fix.

## External apps

Apps that are not part of the shell cost no memory until they are opened and
none after they are left. Their tiles follow the built-in ones on Home.

An app is a folder under `/data/apps` (your own) or `/usr/share/catalyst/apps`
(the image's) holding a file named `app`:

```text
name = Processes
icon = memory            one of the built-in symbols, or icon.svg; optional
about = what is running  the line under the name; optional
run = top                a shell command line, run from the app's folder
screen = terminal        or "own"
```

(The catalogue's apps say more: an id, a version, what they use, their
credit and licence; see `catalyst-apps/README.md`.) An app can carry its own
icon, `icon.svg`: a Material Symbol in its 960-unit box, drawn on Home as
the shell's own are.

- `screen = terminal` runs the program in the handheld's terminal, which is
  all a script or a text program needs.
- `screen = own` hands it the panel and keys outright. It draws to the
  framebuffer named in `CATALYST_FB` and reads the keyboard itself, and is
  told the look in use (`CATALYST_LIGHT`, `CATALYST_ACCENT`, `CATALYST_TEXT`,
  `CATALYST_CALM`, `CATALYST_THEME`, `CATALYST_WALLPAPER`,
  `CATALYST_CORNERS`, `CATALYST_LETTERS`, `CATALYST_WIDTH`,
  `CATALYST_CLOCK24`, `CATALYST_ISLAND`), who it is (`CATALYST_APP_ID`,
  `CATALYST_APP_NAME`, `CATALYST_PERMISSIONS`) and its own folder for what
  it keeps (`CATALYST_APP_DATA`, `/data/catalyst/app-data/<id>`, which
  outlives updates). The shell draws nothing until it ends, and never hands
  the panel over while the handheld is locked.

**Writing one.** [Catalyst Kit](userland/crates/kit/README.md) draws an app
as the shell draws its own screens, in whatever look the handheld wears:
`userland/catalogue/hello` is the app to copy. A shell script gets the same
screens one at a time from `catalyst-ui` (`menu`, `input`, `confirm`,
`message`, `view`), and `ai app <what it should do>` in the Terminal writes
such an app for you, shows it whole, and puts it on Home on a yes.

A script dropped straight into `/data/apps` (`check.sh`) is an app too, with
no folder needed: write one in the editor and it has a tile.

Ctrl-Q, or Esc held for a second, always comes back Home, from an app that
has hung as well: the program and everything it started are stopped. (A short
Esc still goes to the app.) The image brings one external app, Processes
(`top`), as a working example.

Programs brought to the handheld can be statically linked, as Rust and Go
programs are by default, or linked against the image's musl, as the shell
itself now is (it needs `dlopen`). The C++ runtime is in the image, since
Mesa's shader compiler is C++. `CATALYST_ACCENT` is an accent's name, or
`hue-<degrees>` (0 to 355, every 5) for your own colour.

## Terminal, Files and the editor

Terminal is a real shell (`/bin/sh` on a pseudo-terminal) on the handheld's
own screen, 46 columns by 10 rows at the standard text size. The emulator
behind it handles what shells, `vi` and the usual tools print: cursor
movement, colours, scrolling regions, the alternate screen. The session
outlives the screen, so going Home and back finds it as it was. Esc belongs
to the programs in it; Ctrl-Q (or Esc held) returns Home. Page Up and Page
Down scroll back. Ctrl-Shift-C picks lines to copy and Ctrl-Shift-V pastes
(see *Clipboard and quick capture*).

Files browses the storage (starting in `/data`), makes a file with `n` and
deletes one with `d` pressed twice. A link to a folder opens the folder;
devices, pipes and sockets are listed but never opened. Enter opens a text
file in the editor: arrows move, Ctrl-S saves (through a temporary file put
on the card before it replaces the old one, so a power cut cannot leave half
a file), Ctrl-Q closes, Ctrl-K removes a line; Ctrl-C copies the line,
Ctrl-X cuts it and Ctrl-V pastes at the cursor. A file comes back out as it
went in apart from what was changed: tabs stay tabs (shown as →, and Tab
types one in a file indented with them), Windows line endings stay, a missing
final newline is not added, a script keeps its permissions, and saving
through a link changes the file it points at.

`h` on a file shows it as bytes, however large it is (only the rows on
screen are read): eight to a row with the offset and the characters beside
them. `g` goes to an offset (`0x1f0` or `496`), `/` finds bytes, written as
hex (`de ad be ef`, `0x7f454c46`) or as text, and `n` the next match, which
is shaded under its bytes. A file too large for the editor says so and
points at `h`. (Not `x`: outside typing, bare X is the down arrow.)

On a PC the terminal is a small stand-in shell, since there is no
pseudo-terminal to use the same way. The real one is exercised by
`scripts/test-arm.sh`, which runs the tests as the ARM build under emulation
and talks to an actual shell through the emulator, and by `scripts/vm.py`,
which types into it on the image's own kernel.

## The developer's tools: Monitor, Net tools, Connect, Actions

Four apps for using the handheld as a pocket Linux machine. Each reads or
works only while it is open (a thread of its own at most, stopped when the
page goes), so none of them costs anything once closed.

- **Monitor**: how the handheld itself is doing, read once a second from
  `/proc` and `/sys`. Four cards: the processor (all of it, each core as a
  bar, the load), memory in use and in all, the processor's temperature
  (amber from 70 °C, red from 80) with the time since start, and network
  traffic in and out; each with the last half minute as a graph. Right (or
  Enter) turns to the processes using the most of the processor, `s`
  sorting them by memory instead. Enter on one opens it: its pid and
  parent, state and threads, memory, priority, how long it has run and its
  command line, read each second. `k` pressed twice asks it to end
  (SIGTERM), `K` twice makes it (SIGKILL); `+` and `-` change its nice value
  (lowering it below where it was needs root, which the shell has on the
  handheld). The shell itself, init and kernel threads are not offered to
  end. On a computer there is no `/proc`, so a simulated handheld stands in
  and says so.
- **Net tools**: the robot finder looks everywhere a team's robot can be at
  once (its address 10.TE.AM.2, the roboRIO by name and over USB at
  172.22.11.2, the radio) and says what answered: NetworkTables (5810), the
  Catalyst Agent (9010), SSH, the web; Enter on one that is a robot makes it
  the robot the shell links to. Ping pings once a second with the replies as
  bars (lost ones in red) and the loss and times; Ports checks a host's ports
  (by default those a robot uses; `p` changes the list, as `22 80
  5800-5810`); Name lookup turns a name into its addresses; the Wi-Fi survey
  lists what is in range by signal, in dBm and bars. They work in the
  simulator too, against the computer's own network.
- **Connect**: saved SSH hosts (`user@host`, `user@host:port`; `e` edits, `d`
  twice forgets), each opened in a terminal through Dropbear's client, which
  asks for a password or a new server's say-so there as `ssh` does. Key for
  servers makes the handheld's own key (ed25519, kept in `/data/ssh`) once
  and shows its public half to put in a server's `authorized_keys`. Below,
  the serial ports there are (USB adapters and boards, by their own names
  from `/dev/serial/by-id`), opened raw at the speed chosen (9600 to 921600
  baud) in the terminal. Ctrl-Q (or Esc held) leaves a session.
- **Actions**: shell commands kept under a name and run with Enter, each in
  a terminal of its own with its output left on screen. Some come ready:
  ping the robot, ask its agent how it is, disk space, memory, addresses,
  the busiest processes, the kernel's messages, the system log. `n` adds
  one, `e` edits, `d` twice removes; `{robot}` and `{team}` in a command are
  filled in when it runs. They are kept in `commands` beside the settings.

## Tools: Calculator, Clock, Notes, Units, HTTP, Share

Six everyday tools, each on Home and in search, all by keyboard.

**Calculator.** An expression typed in full, its value shown faintly as it
is typed and for good with Enter (or `=`). `ans` is the last answer, and an
operator typed first carries on from it (`/7` is `ans/7`); ↑ and ↓ bring
back earlier lines, the last forty kept beside the settings. Tab switches
between two modes:

- *standard*: `+ - * / %`, `^` (or `**`) for powers, brackets, `sqrt abs
  sin cos tan asin acos atan ln log log2 exp floor ceil round min max
  hypot`, `pi`, `tau` and `e`; Ctrl-R switches degrees and radians.
- *programmer*: whole numbers at 8, 16, 32 or 64 bits (Ctrl-W), in two's
  complement, written in any base (`0x1f`, `0b1010`, `0o17`, decimal) with
  `& | ^ ~ << >>` as C binds them. The answer is shown in hex, with its
  signed and unsigned decimal, octal and every bit below (what does not
  fit at a larger text size gives way to the bits).

**Clock.** Three pages, turned with ← and →. *Stopwatch*: Enter starts and
stops, `l` (or ↓) takes a lap, `r` resets it once stopped; laps show newest
first, the fastest in blue and the slowest in amber. *Timers*: `n` starts
one (`5` is five minutes; `2:30`, `90s`, `1h20` as written), Enter pauses
and resumes one (or starts a finished one again), `r` restarts it, `d`
removes it. Timers and the stopwatch belong to the shell, not the page:
they run on when Clock is left, Home's tile shows the nearest one, and a
timer running out is said in the island with the keyboard lit, wherever
the handheld is. *World*: the time here and in the places kept (UTC, Los
Angeles, Chicago, New York, London and Taipei to start with), each with
how far ahead or behind; `a` adds a city or zone (`berlin`,
`America/Denver`), `d` twice removes one.

**Notes.** Plain-text notes, one file each in `/data/notes`, written in the
editor Files uses; a note's first line is its title. A new one (Enter on
New note, or `n`) is stamped at its foot with when it was started and, when
the event schedule knows it, the match coming up (`— Q27 · nov 21 09:45`),
so pit notes find their match. `p` pins one to the top, `d` twice deletes,
`/` searches titles and text as it is typed. A new note left empty is not
kept.

**Units.** One amount in every unit of its kind at once, for the units a
robot is measured in: length, mass, force, torque (N·m, in·lb, ft·lb,
in·oz, kgf·cm, mN·m), speed, turning speed (rpm, rad/s, deg/s, rps),
angle, acceleration, power, energy, charge (mAh, Ah), current, voltage,
pressure (psi, kPa, bar), temperature, data and time. Type a number
against the unit it is in and every other row follows; ↑ and ↓ move to
another unit taking its value along; `-` flips the sign.

**HTTP.** A web request by hand: a method (Enter, ← or → cycle GET, POST,
PUT, PATCH, DELETE, HEAD), an address (`{robot}` is the robot's
own, as in Actions), headers (`Name: value; Name: value`) and a body (sent
as JSON when it looks like JSON). Send, or Ctrl-S from any row, shows the
status coloured by what it means, the time and size, then the body (JSON
laid out) or, with Tab, the headers; ↑ and ↓ scroll. The last twenty
requests are kept and sent again from Earlier requests. Sent with curl, at
most twenty seconds, redirects shown rather than followed. With the demo
robot it answers as the Catalyst Agent would.

**Share.** Something on the handheld as a QR code, large and dark on white,
for a phone to scan: this Wi-Fi network (a phone joins it; the password is
read from wpa_supplicant's own file, and one saved only as a derived key
says it cannot be shared), typed text, a link, SSH to this handheld, and
the team's page on The Blue Alliance. The screen stays on while a code is
up.

## Wi-Fi

Settings › Network › Wi-Fi networks switches Wi-Fi on, lists what is in range,
joins a network (the password is typed on the keyboard) and forgets one. It
drives the system's `wpa_supplicant`; networks are kept in
`/data/wifi/wpa_supplicant.conf`. While Wi-Fi is off the radio's driver is
not loaded at all, and switching it off unloads it. On a PC a scripted set of
networks stands in.

## Tailscale

Settings › Network › Tailscale puts the handheld on your tailnet: it reaches
your other machines from anywhere (SSH to a laptop from Connect, a
dashboard at home) and they reach it. It is off until switched on there,
and while it is off nothing of it runs.

- **Switching on** starts `tailscaled` (the `catalyst-tailscale` service)
  and asks it to connect. The first time, the page shows a QR code: scan it
  with a phone's camera and sign in to Tailscale there (or open the link
  under it on any device). The sign-in and the machine's key are kept in
  `/data/tailscale`, so it stays signed in across restarts and updates.
- **Signed in**, the page shows this handheld's address on the tailnet, the
  tailnet's name, its other machines (online ones with their addresses, the
  others with when they were last seen), how much memory `tailscaled` is
  using, and Sign out (pressed twice). Switching off keeps the sign-in.
- It changes nothing else: no firewall rules (`--netfilter-mode=off`) and no
  DNS (`--accept-dns=false`), and the handheld keeps its own name. Nothing
  goes to Tailscale's log service.

It is our own slim build (`os/package/catalyst-tailscale`): Tailscale
1.102.3, the newest Buildroot's Go 1.27 builds, with only what a client on
the kernel's TUN needs (the OS router, the CLI inside the daemon, the
notification bus, health, port mapping, raw-socket NAT traversal, baked-in
root certificates; Tailscale's own `featuretags --min`, as its
`build_dist.sh --extra-small` does). One static, stripped 13.3 MB program is
both `tailscaled` and `tailscale`. Buildroot's own `tailscale` package is not
used: it switches on nftables, NAT and connection tracking in the kernel,
which this client does without. The kernel's TUN is a module already, loaded
when Tailscale starts.

Memory: run under qemu on four cores, signed out and idle, it holds 5 to 8
MB of its own plus about 13 MB of its program's pages (read from the card,
shared with the `tailscale` command, given back under pressure), so about
20 MB; signed in with a handful of machines, an estimated 25 to 30 MB. The
page's Memory row reads the real figure on the handheld. On a PC, a made-up
tailnet stands in and signs in by itself a few seconds after its code shows.

## Sound

The CardputerZero's codec is an Everest ES8389 on I2C1 at 0x10, with the
CM0's I2S on GPIO18 (bit clock), 19 (frame clock), 20 (into the CM0) and 21
(out of it). The board has no master clock: the codec's MCLK pin is wired to
the I2S data line (R160), so the codec takes its clock from the bit clock.
The left output drives the AW8737A speaker amplifier (enabled by GPIO24) and
the headphone jack's left; the right goes to the jack alone. The jack is a
TRRS with detection on GPIO17 (high while a plug is in, which also cuts the
amplifier in hardware). The handheld's own microphone is an analog MEMS one
on MIC1 (MIC1P, against its ground on MIC1N); a headset's comes in on MIC2.

- **Drivers:** M5Stack's codec driver (`es8389_m5stack`, which clocks the
  codec from the bit clock), their amplifier switch and their board's
  machine driver, from `m5stack-linux-dtoverlays` (`cardputerzero-v5-overlay`
  already describes it all). Two patches of ours: without headphones the
  right channel is mixed into the left for the speaker (6 dB down, so the
  sum does not clip), and the jack no longer switches the microphone, since
  plain headphones would leave every recording silent.
- **The amplifier** is on only while something plays: the kernel switches
  GPIO24 with the playback path and off again five seconds after the last
  sound. Idle it would draw 9 mA and hiss. A program that keeps the device
  open while silent keeps it on, so players close it when they pause.
- **`default`** (ALSA) is what every program uses: playback at any rate and
  format, mixed (dmix) at the system volume and played at 48 kHz, 16-bit,
  stereo; capture from the microphone, shared (dsnoop). The configuration is
  `/usr/share/catalyst/asound.conf`; `catalyst-audio` writes it to
  `/run/catalyst-audio/asound.conf` at boot, where `/etc/asound.conf` leads,
  with USB or Bluetooth headphones in front while they are the output.
- **Volume:** Fn + S and Fn + D (quieter, louder) and Fn + A (mute) over any
  screen, the bar beside the brightness in the control centre, and Settings ›
  Sound. One volume for the speaker, the jack and Bluetooth ("Master" on the
  card, a software volume from -50 dB to 0 dB, linear in decibels), and one
  of their own for USB headphones, both kept on `/data/catalyst`; the keys
  move the one of what plays. Mute silences both.
- **Settings › Sound:** the volume, mute, where sound is playing (speaker,
  headphones, USB headphones or Bluetooth), USB headphones and what they
  need, a test chime, the microphone (the handheld's or a headset's) with
  its level live while the row is chosen, and its gain.
- **Reminders** chime through it as they come due; the pit's have a
  brighter, quicker sound of their own. Muted, nothing plays.

`catalyst-audio status|volume|mute|test-tone|mic|mic-gain|output|prefer|route|amp`
does the same from the Terminal; `amixer -c ES8389Audio` shows every control.

### USB headphones

USB-C headphones with their own converter, or a USB headphone adapter (any
USB Audio Class sound card that plays), work as a phone's do.

- **Where:** USB-C1 or the USB-A port, which hang off the internal hub (a
  GL852G, with the Ethernet chip). The CM0 has one USB port, and the board's
  USB switch gives it either to the hub or straight to USB-C2 (the charging
  port) for a computer. So headphones need Settings › USB on *charging
  only* (a computer's modes set the controller to the device role, from the
  next start) and the switch on the hub's side; Settings › Sound ›
  USB headphones says which of those is missing (it sees the mode, the role
  the controller started in, and whether the hub answers).
- **Plugged in:** mdev loads `snd-usb-audio` by the device's modalias, and
  its rule for sound cards' control devices runs `catalyst-audio hotplug`,
  which routes `default` to them (their own dmix) once the card is whole.
  The speaker's amplifier stays off, as the codec plays nothing. The shell
  watches `/run/catalyst-audio/output` (inotify, on a thread that sleeps
  until it changes): the island says *playing on usb headphones*, and a song
  playing starts again where it was, through them.
- **Pulled out:** `default` goes back to the speaker and Music pauses (the
  player may find its sound gone first; that too is a pause, not a failure).
- **Volume:** their own playback control where they have one (set as
  alsamixer would, with `amixer -M`, and muted by its switch), else a
  software one, "USB Playback Volume" on the codec's card, made and set
  before sound reaches them. It starts at 40% and is kept in
  `audio-volume-usb`.
- **With Bluetooth headphones too:** the ones connected last play; Enter on
  Settings › Sound › USB headphones (or `catalyst-audio prefer usb|bluetooth`)
  swaps. Deep standby stopping the USB host or the radios, and giving them
  back, does not count as connecting.
- **Music standby** leaves the USB host on while they are what plays
  (`catalyst-power deep on keep-usb`); once the music stops, it goes too.
- **Restarts:** where sound goes lives in `/run/catalyst-audio`, so a shell
  restarted with headphones in carries on with them; at boot
  `catalyst-audio start` finds them already plugged in.
- The microphone stays the handheld's: a USB headset's is not used.

### Recording, for programs that listen

Open ALSA's `default` for capture. Ask for what the program wants: 16 kHz,
16-bit, mono is fine and is what speech recognisers expect.

- **Underneath:** the codec records at 48 kHz, 16-bit, stereo, in 1024-frame
  periods (21 ms), shared, so several programs (a wake word and a recorder)
  can listen at once. The microphone is on the left channel; `default` gives
  it on every channel a program asks for. Other rates are converted by
  ALSA's own (linear) resampler; for the best quality at other rates, take
  48 kHz and resample in the program.
- **Gain:** the microphone's amplifier is at setting 8, 18.5 dB by the
  ES8389's datasheet (the driver's own scale calls it 24 dB), then the ADC
  at 0 dB. `catalyst-audio mic-gain 0..14` changes it (4 and 5 are not
  allowed: 6 is 12.5 dB, each step after about 3 dB, 14 is 36.5 dB), kept
  across restarts. The codec's automatic level control is off.
- **Which microphone:** the handheld's own unless `catalyst-audio mic
  headset` (or Settings › Sound) chooses the jack's; the choice stays when
  headphones come and go.
- Recording runs the codec's input side only: the speaker's amplifier stays
  off while nothing plays.

## Bluetooth

Settings › Bluetooth plays to Bluetooth headphones and speakers (A2DP, SBC
at its high quality). It is off until switched on there, and while it is
off the radio is not powered and nothing of it runs.

- **The radio and the console.** The CM0's radio (a CYW43439) is wired to
  the processor's PL011 UART, which the serial console uses on GPIO14/15
  (`ttyAMA0`, the Grove port and the EXT header), so the image starts with
  `disable-bt`. Switching Bluetooth on adds a block to `config.txt` (as the
  developer options' trials do) with our `catalyst-bt` overlay, which moves
  the radio to the mini UART (`ttyS0`) at 921600 baud with its flow control,
  and `core_freq=250`: the mini UART's baud rate is divided from the VPU's
  clock, which must not change under it. The console stays on `ttyAMA0`:
  `cmdline.txt` and the serial login do not change. This takes one restart
  (the page offers it); switching off takes the block out again.
- **The software:** BlueZ (`bluetoothd`, driven through `bluetoothctl` by
  `catalyst-bluetooth`), bluez-alsa (A2DP straight to ALSA) and D-Bus's
  system bus, started by the `catalyst-bluetooth` service only while
  Bluetooth is on. Pairings are kept in `/data/bluetooth`.
- **Pairing** asks nothing ("just works", as headphones do it); paired
  devices are trusted, so they connect again by themselves. While the device
  chosen is connected, `default` plays to it at the same system volume;
  when it goes (switched off, out of range), sound comes back to the
  speaker by itself (a watcher on bluealsa's streams rewrites `default`).
  One program at a time plays to Bluetooth (bluez-alsa 4.3 does not mix):
  Music waits a moment and tries again if a chime has it.
- **Why not PipeWire:** for the same headphones PipeWire needs WirePlumber
  (and its Lua) beside BlueZ and D-Bus: about 20 to 25 MB resident against
  about 7 MB for bluez-alsa, BlueZ and D-Bus together, and the speaker is
  already shared by ALSA's dmix.

## Music

Music plays YouTube Music and the music on the card: search (songs,
albums, artists, playlists), the start page (the home page's quick picks,
or its first playlist; your likes when signed in), a song and its radio
after it, an album, a playlist or an artist's top songs, the library, the
queue (play next, take out, jump to; shuffle and repeat), and a
now-playing page with the cover, where the song is, and the transport. It
plays on behind every other app and with the screen off: Fn + Q (play or
pause), Fn + W and Fn + E (previous, next) work from anywhere, Home's tile
says what is playing, the lock screen, the island and StandBy show it (it
tells `nowplaying` every change, with the song's small cover), and the
volume keys and Bluetooth headphones apply as for anything else. Spotlight
finds the songs Music has listed and those on the card, and offers a search
of YouTube Music for anything typed. Offline, Music opens on the library,
and search looks on the card.

- **Finding a song's stream** (`music/lookup.rs`): YouTube's own player
  API asked as its visionOS app, which is given audio addresses outright,
  so there is no player JavaScript to run: one HTTPS request through curl,
  about 0.3 s, with a visitor id YouTube gives once (kept in
  `/data/music/visitor`). Only if that fails: yt-dlp asked for the same
  client (about 2 to 3 s and 70 MB of Python on a PC), then yt-dlp as it
  is, answering YouTube's player challenge in QuickJS (6 s and 200 MB on a
  PC, 15 to 25 s on the A53): at nice 15, OOM score 800, capped at 400 MB
  of address space, only with 260 MB free, never two at once. Account ›
  Stream finder brings the newest yt-dlp to `/data/music`.
- **Fetching** (`music/fetch.rs`): one worker does every download, one at a
  time: the song playing first, then the next six in the queue (so the next
  starts at once, and in music standby Wi-Fi can switch off until they run
  low), then saves to the library. A song comes in 1 MiB ranges over one
  curl connection (googlevideo slows a whole-file request to the song's own
  bit rate, 35 KB/s; ranges come at full speed, 3 to 9 MB/s), the ranges
  and address in a file of curl's own. At nice 10 with OOM score 800; looking
  ahead waits while less than 80 MB is free or in deep standby.
- **Playing** (`music/player.rs`, `catalyst-play`): from the card whenever
  the song is there (the library, else the played cache), so a song saved
  or played before needs no network at all; otherwise from the cache file
  as it downloads, starting once about five seconds of it are in, waiting
  (and saying "buffering") only if the download falls behind, and seeking
  anywhere already downloaded. `catalyst-play` (`userland/apps/play`)
  decodes with symphonia (AAC, MP3, FLAC, Vorbis, ALAC, WAV) and libopus,
  resamples to 48 kHz only a song at another rate (Opus passes straight
  through), and writes to ALSA's `default` at nice -10. It replaced
  ffmpeg's command line tool, which kept 16 threads for one song: measured
  on a PC paced as ALSA plays, catalyst-play takes 3.6 MB and 0.25% of a
  core and wakes 23.5 times a second (once an ALSA period); ffmpeg took
  5.8 MB and 0.9% and woke 201 times a second. Under a heavy processor load
  with a stalling network, the old player ran dry 13 times in 90 s (4 s of
  silence) and this one not once (`scripts/music-xrun-harness.py`).
  Pausing stops it, so the speaker's amplifier goes off. ffmpeg still plays
  what symphonia does not read (HE-AAC).
- **Kept on the card** (`music/store.rs`): every song played stays in
  `/data/music/cache/<id>.webm` with its cover, to play again offline; past
  the limit (4 GB unless changed in Settings › Music) the songs played
  longest ago make way, never one playing or coming up. Library › Played
  lists them.
- **The library** (`music/library.rs`): `/data/music/library/<Artist>/<Album>/<NN> <Title>.opus`,
  each album with `cover.jpg` (512 px) and `cover-small.jpg` (96 px, which
  the player, lists and the lock screen decode). Songs saved from YouTube
  Music are copied as they are into Ogg Opus (no re-encoding), tagged
  (title, artist, album, album artist, number, year, the song's YouTube id)
  with the cover inside (METADATA_BLOCK_PICTURE; an AAC song stays M4A with
  its `covr`). Your own music (MP3, FLAC, M4A, Ogg, Opus, WAV) goes beside
  it: over SSH (`scp -r "Album" root@<handheld>:/data/music/library/Artist/`)
  or with Files; tags win over the folders' names, a song's own cover or the
  folder's picture becomes the album's, and an album with none gets one
  drawn from its initials (kept in `/data/music/covers`). The index
  (`library/.index`) is read the first time it is wanted and brought up to
  date in the background by each folder's time, opening only files new or
  changed; Settings › Music › Look for new music looks at every file. USB's
  drive mode is the read-only snapshot of match logs, so music is copied in
  over SSH (USB's network mode works too) rather than as a drive.
- **Downloads** (`music/downloads.rs`): Download all on an album, a
  playlist (saved as `library/Playlists/<name>.m3u8` too), an artist's top
  songs or your likes, and Save all on the songs played, each with its size
  before it starts. The queue is kept in `/data/music/downloads.json` and
  goes on after a restart; a song part done goes on from there. One at a
  time behind whatever plays, only over Wi-Fi and only while charging if
  chosen, waiting while the battery is low or in deep standby; pause and
  resume all, retry, take out. A song played before is saved from the
  cache, without the network; each album's cover is fetched once. It shows
  as a live activity while it runs. Signed in, your likes are saved by
  themselves twice a day over Wi-Fi (Settings › Music).
- **Signed out by default:** nothing is sent but searches and the songs
  asked for. To sign in, put a browser's `cookies.txt` for
  music.youtube.com at `/data/music/cookies.txt`; the page says that
  third-party players like this one can break YouTube's terms. The cookies
  go to curl and yt-dlp in files, never on a command line, and Sign out
  deletes them. What is saved is for this handheld: Music shares and
  exports nothing.
- **What it costs:** nothing at rest. While a song plays, catalyst-play's
  3 to 4 MB and a few per cent of one A53 core; the worker sleeps until
  something happens (no polling), and the page draws again only when what
  it shows changes. `catalyst-music-stats` measures it on the handheld.

On a computer (the simulator) a made-up catalogue and library stand in,
with covers drawn from each song's name, and songs play silently.

## Match logs

The handheld pulls `.wpilog` files from the robot over the Ethernet cable,
through two read-only routes added to the Catalyst Agent (`/api/logs` and
`/api/logs/<name>`). Those routes are a change to FrcCatalyst, sitting
uncommitted in `work/FrcCatalyst` (`agent/`), and a robot needs that agent
for logs to appear. Pulling happens in the background while the robot is
linked and not running an opmode, resumes where it stopped, and each log is
summarised once (brownouts, battery low point, health checks fired, loop
overruns, hottest mechanisms, the busiest CAN bus). A summary an older shell
wrote is made again the next time its log is looked at, so trends have
everything. The first time the Assistant needs a match's log it reads it
again, once, into a sheet of facts kept beside it (*Offline answers*); a
cleared log's sheet goes with it. Logs are cleared after 30 days, oldest first
if the card fills; `/data` grows to fill the SD card on first boot. Space is
made for a log before it is pulled, and one the card could never hold is not
started; the space kept free is 256 MB, or a quarter of the partition if
that is less. A cleared log is remembered (`/data/logs/.cleared`) and not
pulled again. A damaged log is summarised up to the damage, never read whole
into memory, and a resumed pull keeps only the missing part even from a
server that ignores the request to resume.

## Match trends

Once two matches have been read, the top of Logs is a Trends row saying what
is getting worse ("battery sagging lower · 4 more", or "nothing getting
worse"); the focus still starts on the newest match below it. Trends shows,
match by match across the last sixteen read, the battery's low point,
brownouts, loop overruns, the hottest motor and the busiest CAN bus, as bars
with the newest match at the right. A measure that is worse in the newest
match than in the five before it (the battery more than 0.4 v lower or under
9 v, a brownout, three more overruns, a motor 6 °c hotter or at 80, CAN 8%
busier or at 90%) is marked, its bar and value in amber with ▲ or ▼. Left and
Right go back through the matches (the match chosen is named at the bottom),
Enter opens it. The demo robot's logs are a day and a half of qualifying in
which the robot slowly gets worse until its newest match browns out.

## Live graphs

In Tables, Enter on a value graphs it (Enter again takes it off; a flag
graphs as 1 and 0), up to four at once; `g` opens Graphs, which is also on
Home. Each value has a lane: its name and reading on the left (the unit read
from the key's name, so `BatteryVolts` is "battery" at "12.4 v"), and its
last minute on its own scale on the right, since graphed values are rarely
in the same units. The fewer graphed, the taller the lanes. Up and Down
choose one, whose range over the minute is at the bottom; Space pauses; `d`
takes one off; Enter opens it in Tables. The robot's recorder samples the
graphed values ten times a second whatever is on screen, so a graph opened
late already has its minute; which values are graphed is remembered. A
graphed value wears its line's colour in Tables. The colours are the signal,
ice (deeper in light mode), amber and ink, each at least 3:1 against the
plot in both tones for every accent.

## The pit: checklist and match timer

The Pit app opens on two cards, the checklist and the match timer.

- **Checklist.** What a team checks before queueing (battery charged and
  strapped in, bumpers, radio, code, mechanisms zeroed, bolts and chains,
  breaker and CAN, driver station, spares), the team's own to change: Enter
  ticks an item, `n` adds one, `d` twice deletes one, `r` clears every tick
  for the next match. Where the robot can vouch for an item, the row says
  what it reads (the battery's volts, whether the radio links, the deployed
  code's version, the busiest CAN bus), amber when it looks wrong. Kept in
  `pit-checklist` beside the settings.
- **Match timer.** A match counted as the field counts it, from the 2026
  game manual (REBUILT): AUTO's 20 seconds, then TELEOP's 2:20 as a 10 s
  transition shift, four 25 s alliance shifts and END GAME's last 30
  seconds. The clock large, the phase under it, what comes next and when,
  and the match as a bar of its phases. Enter starts and pauses, Left and
  Right go to the phase before or after, `r` resets; the island says each new
  phase. It keeps running whatever is on screen, and Home's Pit tile shows it
  ("1:45 shift 2", in amber during END GAME). While the robot is linked and
  publishes its own match clock (`/Catalyst/Match/TimeLeft`, which FrcCatalyst
  2.0 fills from the FMS), that is shown instead, its period told from what
  it counted before (the clock alone cannot tell AUTO's 0:15 from END
  GAME's).

## Batteries

The Batteries app keeps the team's robot batteries (6 to 12 at an event) in
`/data/batteries/fleet.json`: each by its name or number, and its year.

- **The fleet.** A card for each: its state's icon and words (full in 28m,
  resting 6m, charged, used · q22), its health and a trend of it over its
  matches, and the next one to put in marked. `s` sorts by health, ready
  first or by name; `c` puts the one in focus on the charger or takes it
  off; `p` picks the battery for the next match; `n` adds one; `l` makes a
  sheet of QR labels (`labels.png`, US Letter at 300 dpi on Avery 5160
  labels), which Catalyst Companion downloads from its Batteries place. A
  label read in the Camera's scan mode opens its battery.
- **Per match.** When the next match's queue time is ten minutes off (or
  the match twenty, with no queue time) and no battery is picked, the
  island asks, and the app opens on the pick with the suggested battery
  first: the charged, rested one in the best health.
- **Health from the logs.** Once a match's log is on the handheld, the
  battery that was in is read from it: the volts it started at, its low
  point, its sag under load, its brownouts, and where the log has the
  robot's total current (a PDH's `TotalCurrent`, AdvantageKit's
  `SystemStats/BatteryCurrent`), its resistance as ΔV/ΔI, fitted with time
  beside it so the charge falling over a match is not taken for resistance.
  Without current, the sag stands in. A battery whose resistance rises a
  quarter above its first matches (or past 30 mOhm), whose sag grows by
  0.6 V (or past 3.2 V), or that browned out in its last three matches is
  flagged to retire soon.
- **Charging and rest.** On the charger, a reminder comes after an hour
  (Reminders) to take it off; off, it rests a quarter of an hour before it
  counts as charged.

`catalyst-shell --battery-shots <dir>` draws its pages in both tones at each
text size.
## Mech and Gamepad

**Mech** works a mechanism out from its motor: a gear train (gears, belts
and chains, typed as teeth `12:60`, Left and Right for the kind), a
drivetrain (free and real top speed, acceleration, time to cover a
distance, pushing force, the current where the wheels slip), an arm
(holding current at its worst angle, gravity's torque, time to move), an
elevator (speed and current with its load, the most it can hold) and a
flywheel (spin-up and recovery). Tab steps through the numbers and they are
typed straight in; the card on the left shows the two that matter and a
graph, which glides to each new answer. The motor model is ReCalc's (a DC
motor, linear between its free and stall points, under a stator current
limit), over the motor table in `apps/shell/src/mech/motors.tsv` (Kraken
X60 and X44 with and without FOC, NEO, NEO 2.0, Vortex, NEO 550, Falcon
500, Minion, Pulsar, CIM, mini-CIM, BAG, 775pro), each line's source named.
Ctrl-S keeps a mechanism by name in `/data/mech/`.

**Gamepad** checks a driver's controller in the USB-A port (Xbox, PlayStation,
a Logitech F310 in either mode, any HID gamepad, read through evdev and
found as it is plugged in). It shows both sticks, the triggers, the D-pad
and every button live, every axis it has as a bar, and rumbles (`r`). Its
check: two seconds hands off (drift and shake), then both sticks rolled
round their edges (full throw, and how often reports come); it suggests a
deadzone and says good, fair or worn. Enter keeps the result, named, by the
controller's ID in `/data/gamepad/`, and the last page lists them best first:
the one to bring is on top. USB-A needs Settings › USB on charging only and
the USB switch on the hub's side; the page says so when it is not.
## Scout: match scouting

Scout is match scouting made for the keyboard, for a scout in the stands.
Each scout is given a place on the field (red 1 to blue 3, `s` changes it)
and Scout opens on the next match and the team at that place there. The
event's matches, every team's, come from The Blue Alliance with the
Schedule app's key and are kept for the stands; until they come, the
team's own matches stand in, and a match can be typed in by hand.

- **The form** is the season's game as data: `rebuilt-2026.json` ships for
  2026 (REBUILT), and a form put at `/data/scout/form.json` replaces it for
  a new season with no new shell. Its sections are AUTO, TELEOP and END GAME
  on the match clock, the whole match (fouls), and after the match (ratings,
  notes); its fields are counts, toggles, choices, ratings and text, each
  with its points. A key adds one (`q` fuel in, `w` missed, `e` passed, `r`
  and `t` the tower, `y` and `u` fouls, `o` stopped); Shift with it, or the
  key under it, takes one away; `del` undoes the last change. Space starts
  the clock as the match starts (or the first count in AUTO does), and the
  form turns with it; Left and Right turn it by hand.
- **Records** are kept one a team a match in `/data/scout/records/`, with
  who changed what and when.
- **Share**, with no internet: a match's or the whole event's records as QR
  codes (several, shown one after another, each a few whole records as
  plain CSV text a phone can read), read in with the Camera's scan mode,
  where they import as they are read; a code read twice adds nothing, and
  of two versions the one edited last wins. And a CSV file in
  `/data/scout/export/` for Catalyst Companion to download through Files.
- **Teams and the picklist.** Every team's averages with a line over its
  matches, sorted by any metric (Left and Right); a page per team with each
  metric's trend and the scouts' notes; a picklist put in order with `u`,
  `d` and `t`, with notes (`n`) and teams not to pick (`x`) kept below.
- **Practice.** A cycle timer for drive practice: Space splits, Left and
  Right choose the driver, Enter ends the session, which is kept with each
  driver's average and best.

`catalyst-shell --scout-shots <dir>` renders its pages from a demo event.
## Strategy: the match plan on the field

The Strategy app is a board for the drive team: the 2026 field (the same one
the Robot app draws), the team's alliance on the left as its drivers stand,
and a board for each of the team's matches, filled from the schedule with
all six robots at their starting lines, each on a chip of its team number.

- **Drawing, by keys.** F X Z C move the cursor half a metre; with Fn (the
  arrows) ten centimetres. 1 to 6 pick a robot; Enter on one picks it up and
  Enter drops it where the cursor is, `r` puts the picked one at the cursor.
  `p` starts a path from where the robot is, Enter adds each waypoint (the
  leg to come is dashed) and `p` or Esc ends it; each robot's paths are in
  its own colour with an arrowhead. `n` writes a short note and `d` a drop
  zone; Enter on a note changes its words. Backspace removes what is under
  the cursor (the last waypoint while drawing), `u` undoes. `+` and `-` zoom,
  the view following the cursor; `?` lists the keys.
- **Phases.** Auto, teleop and the endgame are layers of their own (`a`, `t`,
  `e`, or Tab): a phase starts each robot where the one before left it.
  Space plays them in turn, each robot driving its paths on Detent's springs.
- **Templates and sharing** (`m`). Another match's board; a board kept as a
  template ("our standard auto", "defense on 1507") and put on any match, on
  whichever side the team is; the board as QR codes (version 6, Base45 in
  the codes' alphanumeric mode) that another handheld's Camera gathers in
  any order and opens; and a picture of all three phases in
  `/data/strategy` for Catalyst Companion (its Strategy area).
- **Before a match.** With a plan made for the match being queued, the
  island's queue notice offers it: Enter opens the board.

Boards and templates are kept beside the settings (`/data/catalyst/strategy`).
The field and everything at rest on it are one cached picture: moving the
cursor lays it down and draws only the cursor, and at rest the board asks
for no frames.

## Event schedule

The Schedule app lists the team's matches at the event under way (or the
next one): alliance colour, the time or the result, and while the event runs,
live queueing from FRC Nexus ("now queuing Q27", "queuing soon"). Enter shows
both alliances. The Schedule tile and the glance page's next-match card show
the next match and when to queue.

The schedule comes from The Blue Alliance (API v3: the team's events this
year, then its matches at the one under way), fetched every five minutes, and
from FRC Nexus every 30 seconds while the event is on, both with `curl` over
HTTPS and the keys from setup or Settings › Keys. What was fetched is kept
(`/data/catalyst/schedule.json`), so in the stands with no network it still
shows, saying how old it is. The team is the robot setting's. The Nexus side
follows its published v1 docs; The Blue Alliance's docs could not be fetched
while this was written, so its side is written from its long-standing v3 API
and tested against sample replies, not yet against the live service.

## Git and the robot's code

The Git app starts with the GitHub account, then your repositories on
GitHub, then the ones under `/data/code`, and last a field that clones any
repository by its HTTPS address. Git runs in the background, so a slow card
never holds a frame up.

- **Account.** Signing in needs a GitHub token with access to your
  repositories (github.com › Settings › Developer settings; a fine-grained
  token with Contents read and write is enough). It is typed in Settings ›
  Keys, read from a file there, or sent from a computer on the "set up from
  a computer" page, like the other keys. Git › Account then asks GitHub
  whose it is (`/user`) and keeps the login, name and the address commits
  carry (GitHub's private `…@users.noreply.github.com` one when the email is
  hidden) in `/data/catalyst/github`. Sign out forgets that; the key itself
  stays in Keys until it is cleared there.
- **Your repositories** come from GitHub's `/user/repos` (yours, your
  collaborators' and your organisations', newest first), each with whether
  it is private and when it last changed. Enter clones one into
  `/data/code`, with git's own progress on screen, or opens it when it is
  already there; `r` asks GitHub again.
- **A repository's page**: pull (fast-forward only), push (a new branch gets
  one on `origin` to push to), commit everything with a message, the
  changes as a coloured diff, the history and the branches.
- **History** draws the branch graph beside the commits, each lane its own
  colour, merges joining back in, with the branch and tag names on their
  commits. Enter opens a commit: who, when, the message, the files it
  touched and its diff.
- **Branches**: the one checked out first, then the others, then the ones
  only on the remote. Enter switches, tracking a remote one; uncommitted
  changes come along.
- **Deploy as an Action**, for a repository with `gradlew`: saves
  `./gradlew deploy` in it as an Action (critical, so it asks before
  running), for the robot on the Wi-Fi.

The token never goes on a command line or into a repository's
`.git/config`. Calls to GitHub's API hand it to curl in a header file only
the shell can read, removed as soon as the call ends. Git reaches it
through a credential helper (`/usr/libexec/catalyst/git-credential`, set in
`/etc/gitconfig`) that answers only for `https://github.com`; any other
server, or plain HTTP, gets nothing, and git's requests to store or erase
are ignored. `scripts/test-git-credential.sh` checks that on a computer.
Public repositories anywhere clone and pull over HTTPS with no account.

One repository can be marked as the robot's code. FrcCatalyst publishes the
commit a robot was built from (`Robot/Software/RobotCodeVersion`, from the
team's build stamp through `RobotIdentity`), and the Robot page's `code` row
then says how it stands against the repository here: the latest, so many
commits behind, built from uncommitted changes, or not in this repository.

## App catalogue

The Catalogue app lists the apps of the `catalogue` release of
`TomAs-1226/catalyst-apps` (this project's `catalyst-apps/` folder is meant
to become that repository), and gets, updates and removes them over the
air, into `/data`: nothing of the system is touched. Each app has a page:
what it is, its version, size and licence, what it uses (network, files,
camera…), its credit, and Get, Update or Remove. An update that would use
more than the version on Home says so and asks again; `u` updates every app
with an update, one after another. Spotlight finds what the catalogue
offers, from the last index read.

Every package is signed (Ed25519, as system updates are) and the handheld
installs only what a key it trusts signed: the image's
`/etc/catalyst/apps.pub`, or one added under `/data/catalyst/app-keys`.
Then its hash is checked, every path in it must stay inside its folder,
nothing in it may be a link, and it must unpack to the app the index named,
at that version. A failure at any step leaves what was installed as it was,
and only apps the catalogue installed can be removed from it. The apps:
Sudoku, Battleship, Typing and Orbits (rebuilt from M5Stack's CardputerZero
app store, which `catalyst-apps/STORE.md` surveys), Hello, and three pit
scripts (ping the robot, what is using the card, addresses and routes).
`scripts/pack-catalogue.sh` packs and signs them, `publish-catalogue.sh`
publishes them; `catalyst-apps/README.md` has the whole of it.

## Memory, size and boot

Measured by booting the image itself in QEMU's Raspberry Pi 3A+ (the same
processor family and 512 MB; `scripts/vm.py`), before and after the trim:

| | Before | After |
| --- | --- | --- |
| Memory in use at rest (total less available) | 36.4 MB | 26 MB (25.3 and 26.3 in two runs) |
| Memory the kernel keeps for itself before that count | 27.4 MB | 21.1 MB |
| The shell (its share of memory) | 5.6 MB | 4.5 MB |
| Kernel caches and tables (slab) | 28 MB | 9 to 11 MB |
| Kernel image | 16.8 MB | 10.1 MB |
| `catalyst-shell` | 6.2 MB | 3.3 MB |
| Root filesystem used | 48 MB | 37 MB |
| Image compressed for download | 38 MB | 29 MB |
| Boot to a login prompt, emulator time | 38 s | 24 s |

Counted the strictest way (what the kernel keeps for itself plus everything
in use), an idle system is 47 MB, down from 64. On the handheld the boot
firmware takes another 64 MB for the video processor, which no setting
returns: the camera's image processing runs in the full firmware and needs it
(with the cut-down firmware and 16 MB, which earlier images used, the camera
does not appear). What the system uses is unchanged; there is 48 MB less to
use, about 400 MB still free. The emulator has no panel, keyboard matrix, fuel gauge or radio, so
the board's own drivers are loaded but idle in these figures, and emulator
seconds are not handheld seconds (about six of the 24 are spent waiting for a
panel that is not there): the table compares one build with another.

Since then, HTTPS and git came in: curl, mbedTLS and the certificates added
about 2 MB (in 0.4.2 curl moved to the OpenSSL that Python already brings),
and git about 8 MB once its server, mail, Perl and SVN/CVS tools
(which need Perl, or carry their own 2.3 MB copy of git's library each) are
left out. The root filesystem then used 47 MB, and the download was 33.6 MB.
None of it is in memory until something runs it.

Then the GPU's driver: Mesa (EGL, OpenGL ES 2 and the gallium driver for the
VideoCore, 17 MB of it) and the C++ runtime its shader compiler needs add
about 20 MB. The root filesystem now uses 67 MB of its 96 MB, the download is
39.0 MB, and `catalyst-shell` is 4.1 MB (it was 3.3). Mesa is loaded only once
the shell finds the GPU's device, so under emulation, which has none, the
memory figures above are unchanged by it.

With A/B updates the card image was 513 MB: the boot partition (128 MB, room
for two kernels), two 160 MB systems (68 MB used of each), and /data. System
B is empty in the image, so the download stayed small (40.8 MB, gzip), and
an update from one version to the next is a patch of a few megabytes. From
0.4.0 the systems are 1 GB each and the image 2.2 GB. Most of that is empty,
so the file holds 191 MB of real data, and the download is about what the
system holds.

What changed:

- **Kernel.** On top of the Raspberry Pi configuration,
  `os/board/cardputer-zero/linux.fragment` takes out what is built in and
  costs memory whether or not it is used: virtual machines, PCI and NVMe, the
  Pi 4's and Pi 5's own chips, server networking, containers and accounting,
  32-bit program support, debugging aids. Every USB driver stays, as a module
  loaded when its device is plugged in: serial adapters, drives, keyboards
  and controllers, network adapters. USB storage and the network drivers that
  were built in became modules too. `scripts/build-kernel.sh` rebuilds it and
  lists any switch that did not land.
- **Boot.** Two dozen stock services became five. `catalyst-early` loads the
  panel, key and clock drivers and mounts storage; the shell starts straight
  after; `catalyst-late` (hotplug, the rest of the board's drivers, the
  system log) runs behind it. The services that failed on a read-only root at
  every boot are gone.
- **Idle.** The Wi-Fi driver loads only while Wi-Fi is on. The cable is
  watched by `ifplugd` instead of two shell scripts waking every two seconds.
  The system log is a 64 KB ring in memory (`logread`). The file names the
  kernel remembers from scanning for hardware are handed back once boot is
  done.
- **Size.** The fonts keep Latin, digits, punctuation, arrows and line-drawing
  characters, and only the design axes the UI moves
  (`scripts/subset-fonts.sh`; the full files are in
  `userland/assets/fonts/full`): 4.0 MB became 0.9 MB. Libraries no program
  loads are left out of the image.

## The AprilTag reader

The camera's picture (the IMX219, through libcamera) with every 36h11 tag in
it outlined and numbered, and beside it each tag, nearest first: how far away
it is, how far to the left or right, and how far it is turned (its yaw).
Space holds the picture. It checks what the robot's vision should be seeing.

- The picture is 640 × 480 at up to 30 frames a second (down to 15 when the
  light is low and the exposure long) from the sensor's full-view binned
  mode, so the lens is known: nominally 530 pixels of focal length,
  or a calibration in `apriltag/lens.json` beside the settings
  (`{"fx": …, "fy": …, "cx": …, "cy": …}`, as PhotonVision's calibration gives
  them). Tags are taken to be FRC's, 6.5 inches across their black square.
- **Which way up.** On the CardputerZero the IMX219 sits the other way round
  from what the kernel's `imx219` overlay declares (the Raspberry Pi camera
  board's 180°, which libcamera undoes), so left as it is the picture is
  upside down, and a tag to the right is reported to the left. The camera is
  asked for half a turn (`--orientation 180`): the sensor reads out flipped,
  at no cost, or `catalyst-camera` turns each frame as it copies it where a
  pipeline cannot. M5Stack's own camera app for the CardputerZero asks for the
  same, and `config.txt` keeps M5Stack's plain `dtoverlay=imx219`, so apps
  written for their image see what they expect.
- `catalyst-camera` (`os/package/catalyst-camera`), a small libcamera program
  of the image's own, streams the brightness of each frame to the reader,
  only while it is open; rpicam-apps needs kernel headers newer than this
  toolchain's, and Boost. Each frame is copied out as it arrives and the
  camera's buffer goes straight back; the newest copy is what is sent when
  the reader is ready, so a busy reader skips frames rather than falling
  behind.
- The picture and the reading go at their own paces. Every picture is shown
  as it comes; the detector (AprilRobotics', as PhotonVision uses, on two of
  the four cores, looking at the picture halved) runs on a thread of its own,
  a step lower in priority, and reads whichever picture is newest when it is
  free. When the two went in step, the picture moved only as fast as tags
  could be read, which on the CM0 is slower than the camera.
- libcamera's Raspberry Pi pipeline needs the firmware's image processor (the
  ISP) as well as the sensor. The ISP is reached through `vchiq`, which the
  image does not load at start, so the reader loads `vchiq`, `vc-sm-cma` and
  `bcm2835-isp` the first time it opens. Without them the sensor is found
  (the hardware check's tick) but libcamera sees no camera.
- In the simulator a simulated camera shows tags 7 and 13 in a grey room,
  tag 7 drifting and turning, drawn as the nominal lens would see them and
  read by the same detector; its distance and turn come back within a few
  centimetres and degrees of where it was drawn (tested).

Not yet checked on a CardputerZero: the picture the right way up after the
half turn, the frame rate the CM0 reaches at 30 a second, how often it reads
tags, and the lens figures.

## Camera and Photos

The Camera is the IMX219 as a camera: its picture in colour, photos kept in
an album, and QR codes read. The AprilTag reader is still there beside it.

- **The viewfinder** fills the panel's height at the photo's own shape (4:3,
  227 × 170), with a rail of controls beside it: photo or scan (← → or Tab),
  the shutter, and the newest photo (↓ opens the album on it). Enter or Space
  takes a photo: the shutter presses in, the picture flashes, the photo is
  saved and its thumbnail drops into the corner. `t` sets a timer (3 s, then
  10 s, then off), counted down over the picture; Esc stops it. `g` lays a
  rule-of-thirds grid over the picture. `n` is Night (below).
- **Night** (1.4.0; `n` steps auto, off, 1 s, 2 s, 4 s, remembered; a chip
  in the bar, with its length while it is in play: "☾ 1s n"). On auto it goes
  on by itself once the dark has lasted 0.6 s: the camera's own exposure out
  of room (its tuning stops at 1/15 s and a gain of 10), or under 35 lux by
  its own light meter; off again over 56. Its preview is its own: 1/10 s and
  as much gain as the light needs, up to 24 (the ISP's digital gain past the
  sensor's 10.7), ten frames a second. The shutter takes a **stack**: short
  frames at one exposure, merged by `catalyst-camera` as they come into a
  running sum (`stack.h`: each aligned to the first as one shift, found on its
  brightness at a sixteenth, a quarter and then full size; each pixel weighed
  against the merge so far, in full within three times the noise measured
  from the second frame, none past six, so what moved never ghosts), then a
  gentle noise filter, near-grey pulled half way to neutral (no orange or
  green lamps), and the brightness the frames could not reach given back on
  a shoulder, two stops at most. Its length comes from the motion sensor: in
  the hand, eighths of a second for about a second; braced or set down (the
  gyroscope still within 0.6°/s of its offset for 0.8 s), frames up to a
  second for 2 to 4 s as the dark asks; without one, as in the hand. While it
  is taken a ring counts down over the picture (held, then the stack's own
  first frame in its place), Esc cancels it with no photo, and a jolt (25°/s,
  or 5° away) ends it as soon as a third of it is merged, keeping that. The
  Exif's exposure time is all the frames together, and its description says
  how many ("Night: 8 frames of 1/8 s merged, 1 s in all"). Merged at the
  full size where memory has room for the sums (46 MB) beside 96 MB for
  everything else and a photo being written, else binned (12 MB), else one
  frame.
- **HDR** (`b` in photo mode: auto, off; a chip). Where the highlights are
  blown (or kept only by pulling the exposure down half a stop or more) over
  deep shadows (8% of the picture under 24 of 255), four frames short enough
  for the sky are merged as Night's are, and the shadows given back as it is
  finished. All at one exposure, as Google's HDR+: nothing can ghost between
  exposures, and the merge's lower noise pays for lifting the shadows.
- **Highlights** (photo mode, always): while more than 1.5% of the picture is
  clipped and the rest can spare it, the exposure eases down a sixth of a
  stop at a time (a stop and a half at most, half a stop with a face); the
  photo gives the mid-tones back as it is finished, the highlights on a
  shoulder, and its Exif says the compensation.
- **The exposure lock** (`e` in photo mode, or its chip): read on the middle
  of the picture alone for half a second, then held ("ae lock"), until `e`
  again or another mode. The lens is fixed-focus: there is no focus to lock.
- **Photos are full size, every time.** The preview is 320 × 240 YUV 4:2:0
  at up to 30 frames a second from the sensor's binned full-view mode. A
  photo stops the preview and asks the sensor for all 3280 × 2464 pixels,
  with the ISP's high-quality colour denoise; `catalyst-camera` keeps the
  first frame whose exposure has settled (libcamera's AE state), copies it
  out of the camera's memory and starts the preview again ("hold still", then
  "saving"), and writes the JPEG behind it on a thread of its own at a lower
  priority: libjpeg-turbo, quality 95, the ISP's own 4:2:0 written as it is
  (no RGB copy, nothing resampled), with Exif (camera, lens, exposure, ISO,
  the time and its offset). Photos are written to a temporary file and
  renamed into place, so a photo is never half there.
- **Why it used to be 1640 × 1232.** Every camera buffer comes from the
  kernel's contiguous pool (CMA, 64 MB), which the GPU shares (it keeps 16 MB
  for its binner while the shell draws with it). libcamera's Raspberry Pi
  pipeline keeps four raw frames of its own by default: 39 MB at full size,
  63 MB with the ISP's frame and ours, so the full-size still never fitted
  and every photo fell back to the binned size. Since 0.9 the pipeline keeps
  one (`/usr/share/catalyst-camera/vc4.yaml`, through
  `LIBCAMERA_RPI_CONFIG_FILE`): a full-size photo needs 35 MB. The preview
  hands the sensor raw frames of its own in each request, so it still never
  waits for one. The binned size is kept only as a last resort, after a
  second try, so a photo is never lost; the note says so if it happens.
- **4:4:4?** Not worth it here: the ISP gives 4:2:0, and 4:4:4 would need it
  to give 24-bit frames (two of 24 MB), which the pool cannot hold beside the
  raw frame. Quality 95 on the ISP's own chroma is the best this sensor's
  pipeline gives.
- **Detail mode** (`d` in the Camera: auto, on, off; Settings › Camera ›
  Detail mode) takes a burst instead, the way phones' night and HDR+ modes
  do: the first frame settled, then up to five more with its exposure and
  white balance held (as many as memory leaves room for, 12 MB each). The
  first is saved as the photo at once, and the shutter is free again. The
  frames go, in memory files, to `catalyst-shell --merge-burst`, which runs
  by itself at idle priority (SCHED_IDLE, nice 19, idle I/O: the music
  player at nice −10 never waits on it) on three cores. It aligns each frame
  to the first on a pyramid (one shift for the picture at an eighth of the
  size, then tiles, down to 32-pixel tiles at full size), leaves out any
  tile that moved (no ghosts: the first frame stands alone there), merges
  the rest with weights that fall as a pixel differs from the first's, and
  finishes with gentle local tone mapping and sharpening, softer inside the
  faces the smart camera saw, whose colour it leaves as merged. The
  thumbnail wears a "refining" badge with the seconds left until the merged
  photo takes its place (it keeps the first frame's Exif). Auto takes the
  burst only in real low light (under 25 lux with all of the gain at 1/20 s
  or slower); with Night in play (1.4.0), Night's stack takes its place.
- **Where they go:** `/data/photos`, named for when they were taken
  (`IMG_20261121_140312.jpg`, with `_2` added if two land in the same
  second). Files opens a photo in the viewer too.
- **Pixel mode** (1.2; the modes are now scan, photo, pro, pixel, doc) is a
  toy camera's: each preview frame made small, its colours few and
  dithered, shown live with whole pixels. Our own look, after no
  particular camera:
  - **Size** (`s` steps it): 56 × 42, 75 × 56 or 112 × 84, which land on
    four, three or two panel pixels each in the viewfinder (224 or 225 ×
    168), so no pixel is wider than another.
  - **Palette** (`k`, its swatches in the picker): ink (1-bit), graphite
    (4 greys), ember (a warm 4), tide (a cool 4), print (1.4.0: paper, a
    coral and a teal ink, and where both print), poster (8 colours), crayon
    (16), all our own colours, and auto (1.4.0: eight found in the scene).
    The four ramps map by OKLab lightness, the colour ones to the nearest
    colour in OKLab with hue weighted 1.9 times over lightness (the dither
    makes lightness up; a wrong hue shows), through a 32³ table made once
    for each.
  - **Auto** finds the scene's eight colours by k-means in that same space
    over every third pixel (two rounds on from the last every third
    frame); a small patch of its own colour no centre serves (a red
    bumper, a strip of sky) takes one from the two most alike. They are
    held while a loop records and at the shutter.
  - **Made ready** (1.4.0): the frame shrunk in linear light (every
    pixel's light averaged, so a fine pattern keeps its brightness),
    stretched from its darkest to its lightest hundredth, given the tone's
    curve and the palette's own contrast and vibrance, then sharpened
    within each pixel's neighbours (an unsharp mask that cannot overshoot,
    so edges land on pixel boundaries with no halo). Diffusion works in
    linear light, a ramp's in lightness.
  - **Dither** (`d` steps it, each picker cell a sample of its pattern):
    none, Bayer (ordered, 4 × 4), Floyd–Steinberg (along the rows each way
    in turn) or Atkinson (three quarters of the error passed on: clean
    lights and darks).
  - **Tone:** ↑ ↓ the brightness (seven steps), `-` `=` or the tone's
    picker the contrast (soft, normal, punchy, hard).
  - Each is a chip in the bar with its key; their pickers show each choice
    on the picture while it is in hand (Enter keeps it, Esc goes back), and
    all of it is remembered. `a` opens the album, ↓ being the tone's here.
  - **The shutter** (1.4.0) asks the camera for its full-size still and
    makes the picture from that (decoded at a quarter, area-averaged), the
    auto palette held at the colours in sight; the thumbnail and flash come
    at once. Should the still fail or not come in 20 s, the viewfinder's
    picture of that moment is kept instead. It is an indexed PNG at its
    true size, kept as its original, and one blown up with whole pixels
    for sharing (×8, ×6 or ×4: about 450 across), `PIX_20261123_101500.png`
    in the album. Its flash is the palette's lightest colour over the
    picture's own pixels, taken away in the Bayer matrix's order on
    Material 3's slow effects spring; the shutter's disc is drawn in pixels
    and presses in a step. The timer works as in photo mode.
  - **A loop** (`g`, 1.4.0): two seconds of the viewfinder at eight frames
    a second, the shutter's ring filling as it records (`g` again ends it
    sooner, Esc drops it), kept as an animated GIF at its true size and ×4
    (`PIX_….gif`); Photos plays it, its album tile marked "loop".
  - **A date stamp** (`y`, off at first): the date in a 3 × 5 pixel font in
    the bottom corner, in the palette's colour nearest a warm orange; the
    bar steps aside to show it.
  - **Its cost:** a frame shrunk, made ready, mapped and dithered takes
    0.39 ms at worst on the development PC (112 × 84, auto, Atkinson),
    against 0.13 ms for the plain colour conversion it replaces; about
    6 ms on the A53 at the shell's reckoning of fifteen times slower. At
    rest nothing keeps the frame beat.
  - **Before and after:** `shots/1.3-pixel-quality/` sets 1.3.0 beside
    1.4.0 (viewfinder and still) on photographs from the Kodak test suite
    (released by Kodak for unrestricted use) and the simulated sensor's
    still, with the auto palette's colours for each.
- **Film looks** (1.2): seven of their own, a group after the digital
  looks in the strip (and in the photo editor's looks): Sunlit Slide (a
  daylight slide: punchy, deep blacks), Soft Negative (a portrait negative:
  soft, warm skin, low contrast), Faded Slide (muted, hard shadows),
  Tungsten (a night stock balanced for lamps, its lights glowing), Pushed
  Mono (gritty, hard), Pearl Mono (soft black and white) and Cine (teal
  shadows, warm highlights, a gentle roll-off). Our names and our numbers:
  none claims to match any film.
  - Each has a film's tone (a toe that deepens the blacks, a shoulder that
    rolls the highlights into white, lifted blacks where it wants them) and
    colour response: hue shifts and saturation by range, skin, sky and
    foliage apart, worked on the frame's chroma (a table of U and V) before
    the look's matrix, so the preview pays one lookup a 2 × 2 block.
  - **Grain and halation**, chosen with ↑ ↓ in the strip: off, light or
    strong (remembered). Grain is the picture's own size (about an 800th of
    its width: four-pixel specks on the photo, finer than a pixel in the
    preview, which shows their mean), luminance-weighted and the same on
    each channel, and fixed by a seed (the photo's name), so a still never
    shimmers. Halation is a red-orange glow screened round the highlights,
    gathered at an 80th of the width and blurred about a 70th.
  - The camera program lays the look's colour over the full-size photo as
    ever (its 33³ table); the shell lays the grain and glow on once the
    photo is saved, at idle priority, one photo at a time, the thumbnail
    wearing its "refining" badge meanwhile (after a detail merge, if there
    is one). The photo as taken stays clean in `.originals`, and the Exif
    says the look and its grain ("Pushed Mono, strong grain").
  - **Its cost:** the worst, Tungsten with strong grain and glow on a dusk
    with lamps, 0.56 ms here (the colour 0.34 ms, as any look's; the
    texture 0.2 ms), against 0.18 ms for the plain conversion: about 6 ms
    on the A53 at the shell's reckoning, the frame's budget.
- **Scan mode** reads QR codes from the preview's brightness, about four
  times a second, on a thread of its own (rqrr, pure Rust), so the preview
  never waits for it. A code read is outlined and a card rises with what it
  holds:
  - a Wi-Fi code (`WIFI:T:WPA;S:…;P:…;;`, escapes and all) offers to join
    that network, through the same Wi-Fi page as Settings, which says when it
    has joined;
  - a web address opens in the Web app (lynx). Only `http` and `https` are
    opened, and the address is passed quoted, so a code cannot run a command;
  - a laptop's Claude pairing code (Catalyst Companion's *Claude on the
    handheld*) offers to pair with it (see *Claude*);
  - anything else is shown as text, on a page of its own.
- **Photos** (the album) is a grid of thumbnails, newest first, four across.
  The thumbnails are made on a thread and kept in `/data/photos/.thumbs`, so
  each is decoded only once. Enter opens a photo on the whole panel:
  - ← → go to the previous or next photo;
  - `+` (or Enter) zooms to 2× and then 4×, and `-` zooms back out. Zoomed,
    the arrows pan, and Esc goes back to the whole photo first;
  - `i` shows the details: name, size in pixels and megapixels, the file's
    size, and when it was taken;
  - `d` asks, and `d` again deletes it (its thumbnail goes too).
  - **Pixel pictures** are never smoothed: the viewer shows the true size
    at a whole number of panel pixels each (the largest that fits, then
    twice and four times that, on whole pixels as it pans), and their
    thumbnails are sampled, not averaged. Their details say both sizes;
    they are not edited.
- **Memory.** A photo is decoded at an eighth, a quarter or half of its size,
  whichever is the smallest that still covers the panel at the zoom asked
  for. Even at 4× a full-size photo is decoded at half its size (6 MB), never
  its whole 24 MB. Only one photo is decoded at a time, even when you turn
  through them quickly; until it is ready, its thumbnail stands in.
- **In the simulator** a simulated camera shows a field at the end of an
  afternoon, drifting a little as a hand would, with a Wi-Fi code held up in
  front of it in scan mode. Its photos are written by a JPEG encoder in the
  shell (`jpeg-encoder`, built only for computers), and the album starts with
  six of them. The QR reader reads the simulated code at the preview's size
  (tested).

### Photo documentation: captions, places, the build log (1.4)

The album kept as a build log, the engineering notebook an FRC team keeps:
each photo knows what it shows and where it was taken, and the log reads
them back by day and by place. The shell's `photolog/` does it all.

- **Captions by Claude**, off until Settings › Photos › *Caption photos with
  Claude* is turned on (the line under it says photos are sent to
  Anthropic). Each new photo is shrunk to 1,024 pixels on its long side (a
  JPEG of about 100 KB; 37 × 28 = 1,036 of Claude's 28-pixel image tokens)
  and sent with a short instruction for a robotics team (what it shows, the
  mechanism or task, one or two sentences, never a guessed name) and, as
  context, when it was taken, its named place, and the event and match. It
  goes to Claude Opus 5.5 (Messages API `2026-10-21`, effort low: thinking
  cannot be turned off on Opus 5.5) through the **Message Batches API**,
  which costs half and suits work that can wait: photos waiting are sent
  together once the newest is two minutes old, the batch is looked at after
  a minute and less often after (Anthropic: most within the hour, at most a
  day), its answers taken by each `custom_id`, and the batch deleted at
  Anthropic once read (it would otherwise keep it 29 days). `a` on a photo
  asks at once instead, at full price, with the server's fallback on a
  refusal (`fallbacks: "default"`), as the Assistant has it.
  - **When:** captions on, a Claude key, online, not in deep standby or
    short of memory, and on the charger or over 40%. Offline, photos wait
    and go later. A failure is tried again after a minute, then two,
    four… up to six hours, and given up after eight; a refused key waits
    for the keys to change. The work runs on one background thread only
    while something waits, and never holds the frame beat.
  - **What it costs:** from each answer's `usage` at Opus 5.5's prices ($4
    a million tokens in, $20 out; batches half): about 0.4¢ a photo (1,311
    tokens in and about 100 out). Settings › Photos shows each photo's
    average and the month's total, and a **monthly limit** ($3 to start; $1
    to $50): before a batch goes, the most each photo could cost (its image
    and the instruction in, all 1,500 allowed tokens out: 1.8¢) is held
    against the limit, so it is never passed; past it, captions wait for
    the next month.
  - **The caption** is kept in an **XMP sidecar** beside the photo
    (`IMG_20261121_140312.xmp`, as Lightroom, darktable and digiKam keep
    theirs): `dc:description`, with the place in `Iptc4xmpCore:Location`,
    the town in `photoshop:City`, the event in `Iptc4xmpExt:Event`, and the
    match and who wrote the caption in Catalyst's own namespace. The JPEG is
    never written to, so it stays the camera's to the byte, and a RAW kept
    beside it (`.dng`) shares the sidecar. A caption written by hand stays
    yours: Claude never writes over it.
  - **Not sent:** pixel pictures (a few dozen dithered pixels), edits (an
    `_edit` takes its photo's caption), and photos taken while captions were
    off. The key is the Assistant's (Settings › Keys), handed to curl on its
    input: never logged, never on a command line, never in another file.
- **In Photos**, ↓ on a photo brings a sheet up beneath it and the photo,
  whole, shrinks into the room above: the caption, where it was taken and
  the match (`during q31 · pit · finger lakes regional`), and who wrote the
  caption and what it cost. `t` writes or edits the caption, `n` names the
  place, `a` asks Claude now; ↑ or Esc lets the sheet down. With the
  viewer's chrome, a `↓ caption` chip says it is there.
- **Named places**, offline and private. As a photo is taken, the strongest
  12 access points in wpa_supplicant's last scan are noted with their signal
  (a fresh scan if it saw too little), kept in the handheld's own records
  (`/data/catalyst/photolog`, root's alone), never in the sidecar.
  **Name this place** (`n`) names that fingerprint ("Shop", "Pit", "Home",
  or one named before); every photo there, before and after, takes the name,
  and Settings › Photos › Named places renames or forgets one (its photos
  follow). Two fingerprints are alike by the weight of the signal they share
  (each access point weighs its signal over −100 dBm; the sum of the smaller
  weights over the sum of the larger), an access point's other radios
  counted as one; a place matches at 0.42 with two access points in common.
  Tuned against simulated scans: the same room scores 0.61 and up, another
  day there with its main router off over 0.42 in 99 of 100, the room next
  door that hears seven of the same access points 0.32 at most. A robot's
  radio (its SSID the team number) and phones' hotspots go where the team
  goes, so they are never noted.
- **The event and the match**, from the event schedule it already keeps: a
  photo taken on the event's days, or within twelve hours of one of the
  team's matches, is tagged with the event, where it is held (The Blue
  Alliance's city), and `during Q31` (a minute before to five after), `before
  Q32` (within an hour and a half) or `after Q31` (within the hour).
- **The town**, separately opt-in (Settings › Photos › *Find the town
  online*), since it sends the access points' addresses off the handheld:
  BeaconDB's geolocate API (`POST https://api.beacondb.net/v1/geolocate`,
  Mozilla Location Service's successor, public domain; its privacy notice
  says queried addresses and answers are not recorded), with at least two
  access points (Ichnaea's floor), never a hidden network or one named
  `…_nomap`, the IP and cell fallbacks turned off, and a User-Agent that
  says only `CatalystLinux-Photos/1.4`. The position becomes a town on the
  handheld from GeoNames' towns of 5,000 people or more (70,113 of them,
  1.7 MB, CC BY 4.0, carried in the shell, so Nominatim is never asked):
  "West Henrietta, NY", "near …" past 8 km. Only photos with no named
  place and no event are looked up, and a photo alike enough to one looked
  up before takes its town without asking.
- **A photo's place line** is its named place, else the event and its
  venue, else the town.
- **The build log** (`l` in the album): days, newest first; in each, the
  places in the order the day reached them, each photo with its thumbnail,
  time, match and caption. Enter opens the photo. `e` **exports** the day,
  its event, its week or everything as Markdown with its photos into
  `photos/Build log/2026-11-21 Finger Lakes Regional/` (`build-log.md` and
  `images/`, the photos linked rather than copied where the card allows),
  where Catalyst Companion's Files and a copy of the card find it; Claude's
  captions are marked as Claude's. `s` twice **sends the day to Team** as a
  few short messages (Team carries text, 200 characters a message, no
  pictures): what the day was, then its first three captions.

In the simulator the photos are said to be in a made-up shop, the event is
the demo robot's, and Claude and BeaconDB answer from a script in their own
shapes (`CATALYST_AI_LIVE=1` asks the real ones). The tests use stand-ins for
both on the computer, answering as their documentation shows; the one real
caption (`a_real_caption`) runs only when asked for, with
`ANTHROPIC_API_KEY` set. Pictures: `catalyst-shell --photolog-shots DIR`
(`shots/1.4-photo-log`). Not yet tried against the live services or on a
CardputerZero: a real batch's turnaround, BeaconDB's answers for the team's
own shop, and how the fingerprints of real rooms score.

Not yet checked on a CardputerZero: how long a full-size photo and a detail
merge take there (estimated: under a second to the picture, about a second
more to write it; a six-frame merge 5 to 8 s at idle priority), and how far
away a QR code can be read at 320 × 240; how long each of Night's frames
takes to merge at full size (estimated 0.1 to 0.15 s on three cores, inside
an eighth of a second's frame), and how still the gyroscope reads on a
bench.

## The smart camera on the Grove port

An M5Stack UnitV (the K210 with the M12 lens, U078-V-M12) plugged into the
Grove port sees for the handheld, on its own processor and KPU: faces, QR
codes, AprilTags with their pose, colour blobs. What it finds comes back as
small results; it takes no photos (0.3 MP), but the Camera's lens switch (↑)
shows its AI view: what it sees, with what it found drawn on it.

- **What it is for.** Faces lean the main camera's exposure toward the
  people in the picture (a face's brightness brought to a face's usual level
  through the exposure compensation the camera's own AE follows), and soften
  the detail merge's sharpening there. Scan mode takes its QR codes (a
  scouting note, a Wi-Fi code) and rests the handheld's own reader. Its
  AprilTags are there for the field view (`smartcam::tags()`: id, place in
  its picture, pose in millimetres).
- **The Grove port.** Settings › Camera › Grove port: Console (the serial
  console and a root login, as shipped) or Smart camera, and either takes
  effect at once (since 0.9.1; no restart). As the smart camera's, nothing
  else uses the port (`catalyst-grove`): `catalyst-serial`'s getty is
  stopped and any session on the port hung up; the kernel's console is
  taken off the port where the kernel lets go of it at run time
  (`/sys/class/tty/ttyAMA0/console`), held to emergencies (`dmesg -n 1`),
  and SysRq is switched off (a serial console reads a break and a letter as
  one); then the shell opens the port raw and powers the camera. The camera
  is powered only while `catalyst-grove ready` finds all of that true, and
  nobody else holding the port. Its link is framed with a CRC and resyncs on
  junk, and main.py never sends until spoken to, so a kernel emergency line
  that still got there is junk it drops, and nothing it sends can reach a
  login. From the next start on, this system's kernel command line says
  `console=null` (the kernel's ttynull, built in since 0.9) for
  `console=ttyAMA0`, so the boot log never goes there; the 5 V is off from
  early in every start. Back to Console is also at once: the shell lets go
  of the port, its 5 V goes off, the kernel's log level and SysRq come back
  and the getty starts; the kernel's own messages return to the port from
  the next start. The updater carries the choice into each system it
  installs (the boot pack's command line still says ttyAMA0), and a start
  that finds the console back on the port quiets it at once and puts the
  command line right for the next. A kernel without ttynull keeps its
  console on the port at start and has it quieted early in each one.
  config.txt is left alone. The USB serial console (ttyGS0) is untouched
  either way.
- **Power only when used.** The Grove 5 V is on while the Camera is open
  (or something else holds the camera, or its status page is open), kept
  warm 15 s after, then off. The AI view says "waking the smart camera…"
  with the seconds, then how long it took to start (main.py answers two or
  three seconds after power: MaixPy, the sensor, the face model) and the
  link's rate. It is given 12 s before the 5 V goes off for a second and it
  is tried again.
- **Its power, from the board (CardputerZero schematic V0.6.1).** The Grove
  5 V comes from the 5.2 V boost (VSYS_5V, an SY7088) through an AW35112FDR
  load switch (reverse-current blocking, a controlled rise; enabled by the
  I/O expander's G4, `grove_5v_out`, active high), and the schematic rates
  it at 0.5 A at most; on battery the whole 5 V rail has under 3 W left over
  the CM0. M5Stack rates the UnitV at 5 V, 500 mA. So the Grove port can
  just carry it, with nothing to spare at its peaks (the KPU, the sensor
  starting), and a tired battery or a long cable can tip it over. What that
  looks like: a camera that starts again by itself, or one that never
  answers. The link counts the first (a start far longer than a start
  takes, or one found again after it went quiet having been up for less
  time than it was gone), and the status page says "give the UnitV its own
  USB-C power". Its own power: a USB power bank (or a charger) into the
  UnitV's USB-C, the Grove cable still in for the link (its 5 V switch stays
  on: the port's data lines pass only while it is on, through an FSW7227
  whose enable follows it; the load switch blocks current coming back).
- **The link.** Frames: a sync word (`C5 7A`), the kind, a sequence number,
  the length with a check of its own, the payload, a CRC-32; junk between
  frames is skipped. 115 200 baud to start, then up a step at a time (460.8
  k, 921.6 k, 1, 1.5, 2, 3 Mbaud: the PL011's limit at its default clock;
  the K210's UART runs from a 195 MHz clock with a fractional divider), each
  step asked and answered at the old rate, then a ping heard and answered at
  the new one; the first that fails sends both back to the last that held
  (main.py goes back by itself after a second with no frame). Too many
  frames refused: a step down. The handheld says something every two
  seconds; nothing heard for five, and both go back to 115 200 and find
  each other again. At 3 Mbaud a QVGA preview (6–10 kB) takes about 30 ms
  on the wire, so the AI view runs at the camera's own pace (10–15 frames a
  second); at 115 200 it would be about one a second. The port is opened
  fully raw (no XON/XOFF, no RTS/CTS, nothing a getty left set), and
  `catalyst-grove power on` holds the port's lines on the UART (GPIO4,
  `grove_fun`, low; high would route them to I2C1), switches the 5 V on and
  reads it back: a switch that is missing or does not hold is an error, said
  on the status page, never taken for on.
- **Its program, kept up to date over the Grove port (0.9.4).** When the
  camera answers with an older main.py or face model than the image's
  (`/usr/share/catalyst/unitv`, by the stamp's SHA-256), the new ones go
  over the link: each file begun with its size, CRC-32 and an id, then in
  chunks (4 kB, 1 kB below 921.6 kbaud), each answered with how much the
  camera holds (a transfer cut off by the power or the link resumes there),
  then read back on the camera and checked whole (one that fails is sent
  again). main.py writes each as `name.new`, and on the commit moves them
  all into place with the old ones kept as `name.old`, from a journal (a
  commit cut off is finished at the next start), and starts again. The
  firmware's frozen boot counts the new program's starts: two that never
  reach the handheld, and the third start has the old files back (the
  status page says so). The keyword spotter (`kws.kmodel`) comes the same
  way. The island shows it under way, as a download. The firmware itself
  cannot go over the Grove port (flashing it needs the K210's boot pin,
  which only the USB bridge's DTR and RTS reach): when the camera does not
  run Catalyst Coprocessor at the image's firmware number, or its program
  is 0.9.3's (which takes no update over the link), the status page and a
  notification say "USB-A, once", and only then.
- **Settings › Camera › Smart camera** (Enter on the row) shows how it
  stands, live: the 5 V and for how long, the bytes each way, the frames
  and those refused, the rate in use and the fastest that failed, the
  camera's hello (its program, MaixPy), how long it took to start, its
  program's update, the last error; and above them what it means: "no bytes
  from the camera: check the cable, or give the UnitV its own USB-C power",
  "bytes but no frames: the wrong speed, or an old program", "the camera
  answered: program v2 · MaixPy 0.6.3". While open it holds the camera
  awake. `c` writes a short report to `/data/logs/smartcam-report.txt` (and
  copies it) to show or send; `u` checks its program again. The camera's own
  RGB LED says how it stands too: amber from main.py's first line (it has
  power and MaixPy started it), green while it listens, blue once the
  handheld has spoken to it, violet while an update arrives, red if its
  sensor did not start.
- **Alignment.** Side by side in a case, the two cameras look the same way
  a few centimetres apart: the smart camera's 80° picture maps into the
  IMX219's 62° by a scale (from the two lenses, about 1.1) and an offset.
  `a` in the AI view lays its picture over the main one's at half strength:
  the arrows move it, `+`/`-` size it, `r` resets, Enter keeps it.

### Catalyst Coprocessor: the UnitV's own firmware

The UnitV runs a MaixPy of Catalyst's own, built from MaixPy at the commit
M5Stack ships (d8901fd22) by `tools/unitv/firmware/build.sh` (WSL or Linux;
it fetches Kendryte's GCC 8.2, CMake, pyserial and MaixPy's tree as
tarballs pinned by commit and SHA-256 in `versions.lock`, applies
`patches/`, adds `cmodule/` and `frozen/`, and builds under
`~/catalyst-coprocessor-build`, never the image's tree; two clean builds
give the same SHA-256). It is 1.84 MB (Sipeed's M5StickV build: 2.10 MB);
in the K210's 6 MB of main memory it leaves 3.3 MB for frames and models
(Sipeed's left 2.5 MB), with 768 kB for Python's own objects; the KPU has
its 2 MB besides. What changed:

- **Only what the UnitV uses:** no LCD, audio, network, sockets, ciphers,
  NES, video, LVGL, ulab, editor, IDE protocol, microphone array or MaixPy's
  closed speech recogniser; kept: the sensor, the KPU (kmodel v3 and v4),
  image (AprilTags 36h11, QR codes, blobs, JPEG), UART, the filesystem, the
  LED.
- **A frozen boot that always runs the program**, `/flash/main.py` (sent
  over the Grove port as before), after finishing or rolling back an update;
  if main.py is missing or stops with an error, a frozen safe program
  answers the handheld, says why, and takes a new main.py (one on trial is
  rolled back first). Sipeed's M5StickV boot ran `boot.py` and then
  `sys.exit()`, which is why main.py never started on the UnitV.
- **`SPIFFS Error Code -10002`** was SPIFFS_ERR_NOT_FOUND, printed by
  MaixPy's `os.remove()` of a file that is not there (the program's end of
  an update trial, at every start) before it raised the usual OSError:
  harmless. The program no longer removes what is not there, and the
  firmware no longer prints it.
- **Power:** MaixPy's `time.sleep_ms` was a busy loop and its idle task
  spun; here a delay sleeps a scheduler tick at a time and the idle task
  waits for an interrupt (`wfi`). The `catalyst` module sets the CPU's clock
  at run time (PLL0 again, the time base kept continuous on the CLINT's
  timer, every UART's divisor set again; MaixPy itself could change it only
  through `freq.conf` and a restart), gates the KPU's clock and stops PLL1,
  and powers the OV7740 down (PWDN, its XCLK stopped).
- **Speech front end** (`tools/unitv/speech/fe.c`): 40 log-mels every
  20 ms, a voice detector, and the keyword spotter's window, in C, as the
  audio arrives (well under 1% of the CPU at 400 MHz).

**Its states** (currents at the Grove 5 V are estimates from the parts'
figures, not yet measured: a USB meter on the UnitV's own USB-C or the
handheld's battery current will tell):

| State | What runs | Current (5 V) | Back to work |
|---|---|---|---|
| Off | the handheld's 5 V switch off | 0 | 2.2–2.5 s (MaixPy, the program) |
| Idle (default) | CPU 100 MHz waiting for interrupts, sensor down, KPU off, LED dark | ~25–40 mA | its next look at the link, ≤ 30 ms; a pipeline's first result ~0.25 s (the sensor's exposure settling) |
| Listening | the talk key's audio arriving, the front end at 100 MHz | ~30–45 mA | a command ~10 ms after the last audio (the KPU ~1 ms) |
| Active | the pipelines asked for, at their pace, 400 MHz | ~120–150 mA (tags); ~160–220 mA with faces on the KPU and the preview | – |
| Before (Sipeed's MaixPy, 0.9's main.py) | busy loop at 400 MHz, the sensor always on | ~110–140 mA even doing nothing | – |

The handheld asks only for what the screen in front needs (the Camera's
exposure: faces 5 a second; scan mode: codes 10; the field view: tags 15;
the AI view: everything as fast as it goes) and sends IDLE when nothing is;
with nothing heard for 6 s the camera idles by itself. It stays powered 15
s after its last use (or always, with Settings › Voice commands ›
Coprocessor › kept ready), then its 5 V goes off. Version 3's link adds:
`PIPE` (pipelines, pace, idle time), `IDLE`, `TIME` (the camera's clock
against the handheld's, the exchange with the shortest round trip of the
last eight; results carry the camera's ms of capture and arrive as the
handheld's `Instant`), `HEALTH` (state, pace, errors, memory, CPU clock;
the K210 and OV7740 have no temperature sensor), `AUDIO`/`AUDIO_END`/
`HEARD`/`COMMAND` (speech), `CALIB` (the tag pose). Settings › Camera ›
Smart camera shows its state, firmware, pace, memory, clock offset and wake
time, and `t` calibrates the tag pose: a 36h11 tag of known size (165.1 mm
FRC tags, or 150, 100, 200 mm) held square-on at 0.5 m and 1.0 m by tape
measure; the camera keeps the focal length and the pose's scale in
`/flash/intrinsics.json` (until then, the lens's 80° figures).

**Voice (commands first, then dictation).** Hold Alt and say a word: the
audio streams to the camera while the key is held, and on release its
keyword spotter (a 6.6 M-multiply CNN on the KPU, 94 kB; trained on
Google's Speech Commands, CC-BY-4.0; `tools/unitv/speech`) answers. The
words: yes, no, up, down, left, right, on, off, stop, go, zero to nine,
each with an action in Settings › Voice commands (one to six send Team's
six calls; the arrows, Enter, Esc, Home, timers, music, the assistant,
apps), plus up to four words of your own, each taught by saying it three
times. Measured on Speech Commands' test speakers in nncase's simulator:
95.7% top-1 on the twenty words; at the 0.75 threshold used, 85% of
commands acted on, 0.4% taken as the wrong word, 0.9% of other words and
no silence taken; taught words found 73% of the time at 1.9% false
accepts. Anything that is not a command, or a tap of Alt (hands-free: it
listens until 0.6 s after you stop), is dictation: only the voice's span
(the camera's voice detector, or the handheld's when no camera answers) goes
to Whisper tiny.en on the handheld (Settings › Offline dictation) or to
OpenAI, so silence is never transcribed and a command never is.

**Building and flashing the firmware:** `bash tools/unitv/firmware/build.sh`
(about a minute after the first download), then commit
`catalyst-coprocessor.bin` and `.txt` (the package checks its SHA-256);
raise `tools/unitv/firmware/FIRMWARE` when the firmware changes, so
handhelds offer it over USB-A. `python tools/unitv/test_protocol.py` and
`tools/unitv/speech/test_fe.py` check the program and the front end on a
computer.

**Setting it up, once, from the handheld (0.9.1).** Plug the UnitV's USB-C
into the handheld's USB-A port. The shell notices a K210 board on its USB
serial bridge (the UnitV's FTDI FT2232, which Sipeed's CH552 boards also
present; a CH340 or CDC-ACM bridge such as WCH's CH9102 when it names itself
M5Stack, UnitV, Sipeed or Maix), asks it over MaixPy's REPL what it runs,
and the island offers "install on the camera" (also in Settings › Camera ›
UnitV, which opens the same page). Enter, then about a minute
(`unitv.rs`, on a thread of its own; the page shows each part and a bar):

1. **The firmware, Catalyst Coprocessor** (below), unless the camera already
   runs it at this image's number: written through the K210's ISP as
   kflash.py does it. DTR and RTS reset the K210 into its boot ROM (both
   wirings kflash.py knows are tried), the ROM takes kflash.py's flash
   loader into SRAM, and the loader writes the flash at 1.5 Mbaud (115 200
   if the bridge cannot), 64 KiB at a time, every request SLIP-framed with a
   CRC-32 and answered.
2. **The face model** at 0x300000, where main.py loads it, the same way.
3. **main.py**, into the camera's `/flash` over the raw REPL the way
   mpremote writes files (raw-paste mode where MicroPython has it, which
   MaixPy's older one does not), read back to check. An older Catalyst's
   `/flash/boot.py` goes: the firmware's own boot runs main.py now (and
   never a card's). The keyword spotter is left to the Grove port, where it
   takes under a second (over the REPL it would take most of a minute).
4. **A version stamp** (`/flash/catalyst.json`: this release, the firmware's
   number, main.py's and the models' SHA-256), a soft reset, and a hello on
   the framed protocol over the same USB line: main.py answers there as on
   the Grove port.

The stamp is how a later Catalyst knows: when its main.py or model differs,
a camera running 0.9.4's program or later takes the new ones over the
Grove port by itself (above); an older one is offered "update on the
camera" the next time it is on USB-A, and only main.py (and the model, if
it changed) is written again. Then the Grove port as the camera's: the
install page's Enter does it when the port is still the console (or
Settings › Camera › Grove port › Smart camera), and the UnitV into the
Grove port. The island's "install on the camera" notice opens the install
page with Ctrl-Enter while it shows (any island notice that leads
somewhere does, since 0.9.4; otherwise Ctrl-Enter is search, as ever).

What the image carries for this, in `/usr/share/catalyst/unitv`
(`catalyst-unitv` 2.0, 2.4 MB, with `SOURCES` and the licences): Catalyst
Coprocessor (`catalyst-coprocessor.bin` and `firmware.version`, built from
this source tree, below), Sipeed's face model (MaixPy_scripts, MIT), the
keyword spotter (`kws.kmodel`, `kws.json`; trained on Speech Commands,
CC-BY-4.0), kflash.py's flash loader (its ISP_PROG; Kendryte, MIT) and
main.py. The USB serial drivers are modules: FTDI and CH340 were already in
the kernel; CDC-ACM is added in 0.9.1 (`CONFIG_USB_ACM`). The UnitV M12's
bridge is an FTDI FT232 (`0403:6001`, one port). USB-A works while the
handheld is the USB host (Settings › USB › charging only).

**Without the handheld,** from a computer: `kflash -p COM5 -b 1500000
tools/unitv/firmware/catalyst-coprocessor.bin`, the face model with `kflash
-p COM5 -b 1500000 face_model_at_0x300000.kfpkg`, then `mpfshell -o
ser:COM5 -c "put tools/unitv/main.py main.py"` (and `kws.kmodel` from
`tools/unitv/speech` the same way, or let the Grove port send it). The
firmware never runs a microSD card's main.py (the UnitV has no slot).

main.py never sends a byte until the handheld speaks to it, and listens on
both Grove pins (G34, G35) until the handheld's hello says which is its RX,
so a crossed cable works and no pin is driven against the handheld's (and
on its USB serial line, for the check after an install; a Ctrl-C there
still stops it, which is why the handheld's hello never holds one). Its
models: Sipeed's YOLOv2 face detector (MaixPy_scripts, MIT; 320 × 240 in,
about 380 kB); no object model (Sipeed's 20-class VOC model states no
licence). The rest is MaixPy's own vision (QR, AprilTag 36h11, LAB
thresholds for blobs). To check on the UnitV: which way up its picture is
(`FLIP`, `MIRROR`), the tag distance against a tape measure (`TAG_MM`), the
blob colours in the field's light, and whether the Grove port's 5 V holds
it up through its peaks (above: if it starts again by itself, give it its
own USB-C power).

In the simulator a stand-in camera answers behind the same bytes (a person
drifting about, a scouting QR code, tag 7 on the wall, an orange game piece),
starting 1.4 s after power and running at the baud rates' real pace.
`tools/unitv/test_protocol.py` checks main.py's link on a computer against
the same bytes the shell's tests check. The install has a stand-in UnitV
too (`unitv/stub.rs`: the boot ROM, the flash loader checking each CRC,
MaixPy's REPL as its MicroPython has it), which the tests install on and
`CATALYST_SIM_UNITV=bare|new|old|current` plugs into the simulator's USB-A;
`scripts/test-catalyst-grove.sh` checks the port's switch with OpenRC and
dmesg stood in for.

## Remote: a universal remote

The CardputerZero has an infrared LED (GPIO12) and an infrared receiver
(GPIO13). The Remote app learns any remote's buttons and sends them back:

- **Remotes** are kept by name ("TV", "Projector"), each with named buttons:
  `n` names a new one, `e` renames, `d` twice removes.
- **Learning**: `l` (or the last row) listens; point the remote at the
  handheld and press its button. What was heard is drawn as it arrives, and
  named if its protocol is a common one: NEC (and NEC with a 16-bit address),
  Samsung, Sony SIRC (12, 15 and 20 bits), Philips RC5 and RC6, e.g.
  `NEC · 0x04 · 0x08`. Then it is given a name and kept.
- **Sending**: Enter sends a button; held down, it keeps sending it, as the
  remote would (a NEC remote's repeat code, RC5's and RC6's toggle bit kept;
  a new press flips the toggle). A recognised button is sent cleanly at its
  protocol's own timing and carrier (38 kHz NEC and Samsung, 40 kHz Sony,
  36 kHz RC5 and RC6; Sony three times over, as its receivers expect). One
  in a protocol it does not know (an air conditioner's) is sent back exactly
  as it was heard, at 38 kHz.

Remotes are kept in `remotes.json` beside the settings. Underneath, the
shell talks to the kernel's LIRC devices directly (`ir.rs`): the
transmitter is the kernel's `gpio-ir-tx` and the receiver `gpio-ir-recv`,
from M5Stack's own overlay lines in `config.txt` (the receiver with the
empty key map, so a remote in the room is never taken for a keyboard).
Neither driver loads at start: the transmitter is loaded while the app is
open and the receiver only while a button is being learned, since every
edge of infrared it sees is an interrupt; both are unloaded after. In the
simulator there is no infrared: it has two remotes to try, sends are only
timed, and learning hears a simulated TV remote.

Not yet checked on a CardputerZero: the LED's range, and the receiver's
timing (the decoders allow for a receiver lengthening light by a hundred
microseconds or so, tested).

## Level, Compass and the motion sensor

The CardputerZero has a Bosch BMI270 (accelerometer and gyroscope) at 0x68 on
the board's I2C bus and, on the C154, a BMM150 magnetometer behind it on the
BMI270's own auxiliary bus (the C154-V1 has none; the Lite has no motion
sensor at all). What answers is what is offered: the **Level** needs the
BMI270, the **Compass** the BMM150 too; the apps, their search entries and
their Settings rows are left out where the chip is not there, and Home lays
itself out again once the sensor is found (what the last start found is kept,
`motion-sensor` beside the settings, so the tiles are there from the start).

- **Level**: pitch and roll to a tenth of a degree, and a bubble that drifts
  to the high side, turning ice when level (within 0.2°). Stood on an edge it
  reads that edge's angle to level instead (a line across the page stays
  level with the world; "right end low"), as a spirit level laid along a
  frame or an arm does. **Space** zeroes it against whatever it rests on (and
  clears the zero), **Enter** holds the reading.
- **Compass**: the top edge's magnetic heading, held level against the way up
  so it stays true as the handheld tips (and face down). The metal around a
  magnetometer pulls it off true: **Enter** calibrates by turning it round
  once, flat (the rim fills as the gyroscope sees each eighth of the turn);
  the offset it finds is taken away from every reading after (kept in
  `compass.json` beside the settings). It says when a magnet is near
  (over 100 µT).
- **Lift to wake** and **face down to sleep** (Settings › Display, both on):
  while the screen is off, picking the handheld up turns it on for a look
  (off again after ten seconds unless a key follows); while it is on, laid
  face down for two seconds it goes out, whatever is showing, until a key or
  a lift. A lift only counts from lying still, so carried about in a pocket
  or a bag it never wakes itself; a knock on the bench shakes it without
  turning it.

The shell drives the chip itself through `/dev/i2c-1` (`i2c-dev`, loaded first
thing in boot), not through a kernel driver, because standby wants the chip's
low-power mode: watching for a lift, the accelerometer alone runs at 12.5
samples a second in its least-power setting, read four times a second; with
nothing wanting it everything on the chip is off; the Level and Compass run
it at full rate only while open. The BMI270 needs Bosch's 8 KB program loaded
at every power-up (`userland/assets/bmi270`, BSD-3-Clause, the same bytes
M5Stack's image loads), sent in short pieces so the keyboard on the same bus
is never kept waiting. The chips sit turned on the board; the turn is
M5Stack's own (from their Compass app). In the simulator a simulated sensor
lies on a bench, nudged now and then, with a magnetometer whose own offset a
calibration takes away (tested); it never lifts or lies face down.

Not yet checked on a CardputerZero: the sensor answering over the real bus
(its start-up, the magnetometer behind it), the axes as M5Stack gives them
(a heading that runs the wrong way, or a pitch with its sign turned, would
show it), how a lift and face down feel in the hand, and the calibration on
the real board's magnetic field.

## Weather

The Weather app shows the weather where the handheld is: **now** (the
temperature large, what it is like in a few words and an icon for day or
night, what it feels like, the wind, the humidity, and where), the next 24
**hours** along a strip, and the **week** as rows (each day's weather, its
chance of rain, and its low and high on a bar against the whole week's,
today's with a dot at now). Up and Down (F and X) go between the three, and
now folds away under the title as the week comes up; Left and Right (Z and C)
go along the hours. Enter on a day, or on an hour, opens that day: its
temperature hour by hour over its daylight, the chance of rain beneath, its
warmest and coolest hours, and now on today's; Left and Right go through the
week from there. Its Home tile says how warm it is and what it is like in a
word ("27° sunny").

**No key, on purpose.** The forecasts come from
[Open-Meteo](https://open-meteo.com), which serves the national weather
services' models free for non-commercial use with no key and no account.
So there is nothing to sign up for and nothing to type into Settings › Keys,
and no key is built into the firmware, where anyone could lift it from an
image and where one revoked or over its quota would stop every handheld at
once. What goes out is the place's latitude and longitude (and, when a place
is searched for, its name), nothing about the handheld. Open-Meteo's data is
CC BY 4.0; the Place page credits it.

It is fetched with `curl` over HTTPS on a thread of its own: when the app
opens on a forecast older than half an hour, every half hour while it stays
open, and on **r**. The last forecast is kept (`weather.json` beside the
settings), so the app opens on it at once, and offline it still shows, its
bottom line saying so ("offline · as of 13:15"; a failed fetch is tried again
after five minutes). An hour and a half on, the forecast's own reading of now
gives way to that hour's forecast; a kept forecast that has run out (after a
week) says so rather than show old weather.

**Where** is the time zone's city (Settings › Name & time), looked up once
by name with Open-Meteo's place search (the one in that zone, where several
places share the name) and kept in `weather-place.json`; a new time zone
looks again. **l** (or Enter on now) chooses another place: type a city,
Enter searches, Enter on a result chooses it; the first row goes back to the
time zone's city. With the zone UTC and nothing chosen, the app asks for a
place. **Units** are °F and mph in the United States' zones and °C and km/h
everywhere else; **u** switches them, and the choice is kept.

In the simulator the forecast is one captured from Open-Meteo (Sydney on a
November afternoon, `weather-demo.json`, which the tests read too) and the
place search knows a few cities, so nothing needs the network;
`CATALYST_WEATHER_LIVE=1` asks Open-Meteo instead. The fetch, the search and
the kept file are tested against the live services from a PC (an ignored
test, `live_open_meteo`); not yet from a CardputerZero over its own Wi-Fi.

## Claude: the laptop's Claude Code sessions

The Claude app works in the Claude Code sessions on your Windows laptop
from the handheld when you are out, over a phone's hotspot: the sessions,
a conversation as Claude writes it, your messages typed or said, and every
permission request to allow or deny.

**How it reaches the laptop.** The handheld never talks to claude.ai and
holds no Claude sign-in. Catalyst Companion on the laptop runs a bridge
(`catalyst-companion --claude-bridge`, in the tray) that drives the `claude`
CLI there headless and sends back text only. The bridge listens on
127.0.0.1:47318 alone; Tailscale Funnel publishes that port at the laptop's
fixed `https://<laptop>.<tailnet>.ts.net` address, so the handheld needs
nothing but HTTPS (curl), no VPN and no Tailscale of its own.

- **Paired once.** The laptop shows a QR code (its address, a random
  256-bit key, its name), read with the Camera in scan mode; or its address
  and a six-digit code are typed instead (SPAKE2, as Companion pairs: the
  code never crosses, five tries, five minutes). The handheld keeps the key
  in `/data/claude/pairing.json` (root's alone); the laptop keeps it in
  `%APPDATA%\Catalyst Companion\claude\pairing.json`, encrypted to the
  Windows account (DPAPI). Pairing again revokes the old key at the new
  one's first request; Unpair (on either side) revokes it at once.
- **Sealed end to end.** Every request and every event is sealed
  (XChaCha20-Poly1305, Team's seal, now in companion-proto) under keys
  derived from the pairing key, one for each direction; the tunnel sees
  only sizes. A request opens only with the paired key, is taken once and
  only within five minutes of the laptop's clock (a handheld clock that is
  off is told the time, sealed, and asks again); its reply is sealed to it,
  each event to its stream and place. An unknown key is refused unread.
- **Claude Code, headless.** One `claude -p` a turn, in the session's
  folder: `--output-format stream-json --verbose --include-partial-messages
  --permission-mode default|acceptEdits --mcp-config <file>
  --permission-prompt-tool mcp__catalyst-handheld__approve`, with `--resume
  <id>` to carry a session on or `--session-id <new uuid>` to begin one;
  the message goes on its standard input. Nothing secret is on a command
  line: the MCP config is a file in the bridge's folder holding the turn's
  one-off ticket, deleted when the turn ends. Each turn runs in a job
  object, so Stop ends the commands it started too.
- **Permissions.** Whatever Claude Code would ask a person about (a
  command, a file outside the project, the web) goes to the handheld
  through that permission tool, as a sheet: what it wants to do, where,
  the command or file itself, allow or deny. An answer allows that one call
  (never a rule); unanswered for five minutes it is denied. A session asks
  for everything (`default`) or accepts edits in its folder
  (`acceptEdits`), chosen per session with Tab; the bridge takes no other
  mode, so `bypassPermissions` or `auto` can never be asked for from the
  handheld. Your own allow rules in Claude Code's settings still apply.
- **Sessions** are read from `%USERPROFILE%\.claude\projects\*\*.jsonl`:
  the title (yours from /rename, else Claude Code's, else the first
  prompt), the folder (`cwd`) and when it was last written. Only the start
  and the end of a transcript are read (they reach hundreds of MB). A
  session written to in the last 30 s by someone at the laptop is not
  written into from the handheld. A new session begins only in a folder
  Claude Code has already worked in.

**On the handheld** (`claude/`): Claude on Home.

- **Sessions**, newest first, each with its project and when it was last
  worked in; an hourglass while Claude works in one, a hand in the signal
  colour while one waits on an answer. Enter opens one, `n` begins a new
  one (its folder chosen from those the laptop knows), `r` asks the laptop
  again; Unpair the laptop is the last row (Enter twice).
- **A conversation**: your messages on the right, Claude's words as it
  writes them, each tool call one line ("edited camera.rs +12 −3", "ran
  cargo test", with how it went at its end). ↑ ↓ go through it (a long
  answer three lines at a time); Enter on a tool's row opens its detail
  (the diff, the command and its output) and closes it again.
- **The composer** along the foot: type, Enter sends; Alt dictates into it
  (the push-to-talk and offline Whisper of 1.1); Fn-Backspace clears it.
  Tab switches between asking for everything and accepting edits (the chip
  on its left says which); Ctrl-X stops Claude. While Claude works a second
  message waits ("Claude busy").
- **A permission request** grows out of the island's place as a sheet over
  the conversation: `y` allows it, `n` or Esc denies it, ← → choose and
  Enter does what is chosen, Tab shows all of it. Keys are let go for half a
  second as it comes, so a key meant for the composer never answers it.
- **Away from it**, a reply finishing ("reply ready" and its first words) or
  a request waiting ("approval waiting", urgent) is said in the island and
  kept as a notification that opens Claude; a live activity shows while
  Claude works, in the signal colour while it waits on you.
- **How it stands**, said where the content would be: *laptop asleep or
  unreachable* (curl could not connect, or Funnel answered 502 for a
  bridge that is not running), *no internet on the handheld*, *the laptop
  no longer knows this handheld* (Enter pairs again), and *Claude busy*.
- **Power.** The connection is held only while a Claude page is open, or a
  reply or a request is still to come: one curl reading the bridge's event
  stream (a line every 15 s keeps it alive; it stops after 90 s with nothing
  to say and is opened again if still needed). Then it is stopped and
  nothing polls. After trouble it tries again in 2, 5, 10, then 30 s, and
  with no page open gives up after 15 minutes. At rest the pages do not
  keep the frame beat: while Claude works only its three dots move, looked
  in on eight times a second; the transcript's layout is kept until a row
  changes.
- `?` (Fn 1 where it takes text) lists each page's keys; the most used are
  along its foot.

**Setting it up: one button.** Catalyst Companion › *Claude on the
handheld* (in its rail, or on its first page) starts the bridge in the
tray and opens its window. **Set up** does every step by itself and stops
only where you sign in or approve something in the browser; each step
says *done*, *working*, *waiting for you* or *failed*, with what to do:

1. **Claude Code**: installed if it is missing, with Anthropic's own
   installer (`irm https://claude.ai/install.ps1 | iex`, the native install
   from the setup docs; no administrator). If it is not signed in,
   `claude auth login --claudeai` is started and opens the browser; sign in
   there (a code the browser shows instead can be pasted in the window).
   The bridge runs the `claude` command, which keeps its own sign-in apart
   from the desktop app's.
2. **Tailscale and Funnel**: installed if missing (`winget install --id
   tailscale.tailscale -e`; Windows asks to allow it), and its sign-in
   link opened if it is signed out. MagicDNS is checked, and its admin page
   opened only if it is off. Then `tailscale funnel --bg` on the first of
   443, 8443 and 10000 that serves nothing else (here 10000: 443 and 8443
   serve your port 8080); the first time, Tailscale prints a page to allow
   Funnel and HTTPS, which is opened, and once allowed it runs again. The
   port is remembered.
3. **The bridge**: running, and switched on to start with Windows (a value
   under your own Run key; the switch is in its row).
4. **Keep awake**, ticked by default and said plainly before anything
   changes: on mains power only, sleep and hibernate after *Never* and
   closing the lid *Does nothing* (`powercfg /setacvalueindex` on the
   active scheme, then `/setactive`); battery settings are never touched.
   The values before are kept; *Restore my power settings* (in its row, and
   offered on Unpair) puts them back. If Windows wants an administrator for
   it, it asks once.
5. **Pairing**: the QR code and the six-digit code; on the handheld, Camera
   in scan mode at the QR code and Enter, or Claude › Type its address and
   code.

It is safe to stop part way or run again: each step looks first and does
only what is not done (Funnel twice at most: before and after its
approval). At each start the bridge looks again by itself: what drifted
and needs nobody is put right (Funnel turned off by a Tailscale update,
Start with Windows switched off, the power settings changed back), and
what needs you (Claude Code or Tailscale signed out, Funnel to allow again)
is said in a balloon from the tray, in its tooltip and in the window. It
never raises a sign-in or Windows' permission prompt by itself. The setup
keeps what it chose in `%APPDATA%\Catalyst Companion\claude\setup.json`
(the port, your keep-awake choice, the power values before); nothing of
your accounts. The bridge needs nothing after a sleep: Tailscale
reconnects, and the handheld tries again.

**Tested** with a stand-in `claude` that plays recorded stream-json (no
real Claude, nothing billed): sessions listed, a session carried on and its
reply streamed, a new one begun only in a known folder, requests allowed,
denied and left to time out, a turn stopped, an unpaired or replayed
request refused, the six-digit code, revoking. The setup is tested against
a made-up computer (every command behind one interface, nothing installed,
signed in, published or changed for real): a fresh laptop, one half done,
one done already (run three times, nothing changed), a sign-in that never
comes, a code pasted, Windows' permission refused and given, keep awake
unticked, the power settings restored, and the repairs at a later start;
its read-only looks were also run on this laptop. One real run against the
installed CLI (2.1.325) took every flag and the bridge reported its
answer; that CLI was not signed in, so no turn ran. Not yet tried: a whole
turn end to end, Funnel carrying the event stream from a phone's hotspot,
and how far away the handheld's camera reads the laptop's code.

## Assistant

The Assistant app answers questions about the robot, typed on the
keyboard, with the team's own key for **OpenAI** (GPT-6.2 Sol) or **Claude**
(Claude Opus 5.5): Settings › Keys, the handheld's setup, or the page for
setting up from a computer. A third service, **on this handheld**, needs no
key and no internet: it answers from the match logs (see *Offline answers*
below), its words from the on-device model once one is downloaded. With no
key it is the one that answers. Tab › Answers with goes round the services
that can answer; a change of service starts a new conversation. **Effort**
is light (`low`) or medium (`medium`, the default). **Ctrl R** gives the
newest match's report with any service, no model needed.

**Lightweight on purpose.** With OpenAI or Claude nothing of the model runs
on the handheld: each turn is one HTTPS request made with `curl`, as the
schedule and Weather are, on a thread of its own. The key reaches curl
through a file only root can read (`-H @file`, removed straight after),
never on its command line where any process could read it. Claude is used
through its API with a key from the Claude Console, not a Claude Code
sign-in token, which Anthropic allows only in its own apps.

The on-device model is asked the same way, over plain HTTP to its server on
the handheld itself (`127.0.0.1` only; curl is held to `http` there), in
OpenAI's chat-completions shape (`POST /chat/completions`, at most 400
tokens back). Asked about the robot, it words facts it is given (below); asked
anything else, it answers from what it knows, with no tools and no web, and
its server is started when it is first asked and stopped when the service
is changed away from it, two minutes after its last answer, or when the
screen goes off (see On-device model). Esc, or leaving the Assistant while
it writes, stops the answer at once.

- OpenAI: the Responses API, `store: false`, so nothing is kept on OpenAI's
  side between turns; every turn sends the conversation back, reasoning
  items (encrypted) included, so the model keeps its train of thought across
  tool calls.
- Claude: the Messages API (version `2026-10-21`). Thinking blocks go back
  unchanged; the conversation is cached on Anthropic's side
  (`cache_control`), and a request declined on safety grounds is answered by
  another Claude model on the server (`fallbacks: "default"`).

**The web.** It can search the web and read pages: Claude with its server
tools `web_search` and `web_fetch` (`web_search_20260209`,
`web_fetch_20260209`, at most five of each a turn, a fetched page held to
20,000 tokens), OpenAI with its hosted `web_search`. Each shows as a step,
*searched the web: …* or *read thebluealliance.com*, failed ones dimmed with
why. The search results go back to the service exactly as they came
(encrypted content and all), and a turn the server paused (`pause_turn`) is
carried on by itself, up to five times. Under the answer a **sources** line
names the pages it rests on (the ones cited, then the ones read); Enter on
it, with nothing typed, lists them, and Enter on one opens it in the Web app
(lynx).

**Its tools:** what the robot publishes (Catalyst's telemetry by group, and
the health checks firing), the Catalyst Agent's report from the Systemcore,
the match logs pulled to the handheld and each match's sheet of facts (as
offline answers use it), the event's schedule (the team's next
match, and the rest), the live graphs' latest values, the handheld itself
(battery, Wi-Fi, storage, memory, temperature, uptime, version), a text file
under `/data` (at most 64 KB, a folder listed; never keys, Wi-Fi, SSH,
Tailscale, update state, kept conversations or anything named like a secret
or token), and the Actions. It can **run
Actions** by itself, except a **critical** one, which could change something:
its card waits in the conversation, Enter opens a page showing it in full
(what, why, the command exactly as it will run) that starts on *Don't run
it*, and Esc on the card skips it. A no goes back to the model as a no.
Every command it runs is kept as a file in `/data/assistant` (what, when,
why, which model, whether you said yes, and what it printed; the newest 200
stay), where Files opens.

**Conversations are kept**, the newest 20, in `/data/assistant/chats`: each
as the service's own items (so it carries on exactly where it was) with what
the page showed, readable only by root. Tab › Conversations lists them,
newest first; Enter carries one on with the service it was with, **d** twice
forgets it. Tab › New conversation starts afresh.

Up and Down scroll the conversation; Esc clears the line, stops an answer
under way, or leaves; Ctrl N starts afresh. Answers are kept short and plain
for the panel (no Markdown); its text is set at the caption's size so more
fits. At most twelve rounds of tools go into one question.

In the simulator a script answers in each service's own shape (so the real
parsing runs) with the demo robot, the web included: a question about the
rules, the manual or autonomous is searched for, with a source.
`CATALYST_AI_LIVE=1` asks the real services, and the ignored test
`live_services_answer` does so with keys from `OPENAI_API_KEY` and
`ANTHROPIC_API_KEY`. Not yet tried against the live services from this
repository's tests or from a CardputerZero: the web tools' real replies,
whether the Claude Console organization has web search turned on (web fetch
needs nothing), OpenAI taking its `web_search_call` items back with
`store: false`, and the on-device model's server are all still to be seen.

## Offline answers

With no internet, no key, or *on this handheld* chosen, the Assistant says
**Working offline** and answers about the robot from what is on the
handheld: the match logs pulled from the robot (they stay after it is
unplugged), the schedule kept from the last time there was internet, and
the robot itself if it is linked. It opens on the questions it answers best
for the logs there are (the newest match's report; why it browned out, or
what went wrong; what changed since the match before; a hot motor; the two
compared), chosen with Up, Down and Enter, or typed. A question asked of
OpenAI or Claude that fails for want of internet is answered this way too,
saying so.

A small model cannot be trusted to read a log or to do sums, so it does
neither (`userland/apps/shell/src/offline`):

1. **Facts.** Each log is read once, as a stream, into a ranked sheet of
   facts kept beside it (`<log>.facts.json`): brownouts with the voltage,
   when and for how long, and what was drawing at the time; the worst sag
   that did not brown out; how charged the battery started; e-stops, comms
   lost and other disables mid-match (the pause between auto and teleop is
   not one); each CAN bus's peak, time over 90%, time down and error
   counters; loop overruns and the worst loop; each motor's peak
   temperature (and how long over 70 °C), peak current and stalls (drawing
   40 A while its mechanism does not move); motors that dropped off their
   bus; mechanisms short of their setpoint for 2 s or more (asked, and
   reached); health checks and error alerts not said otherwise; exceptions
   the code threw; the auto routine, whether it finished, and how far off
   its start the robot was; the code it ran. Each fact carries its numbers
   and its time into the match ("at 1:18 in teleop"). Measures for comparing
   matches, and every logged value's range, are kept too. Key names are FRC
   Catalyst's, as DataLogManager or Catalyst's own sink records them (a key
   logged both ways is read once), with WPILib's `DS:` entries and the FMS
   table. A sheet is made when a question first needs it, never in the
   background.
2. **Routing.** Rules read the question: the matches it names (`Q31`, `qm
   31`, "match 31", "last match", "the one before", a follow-up's "and
   Q12?"), its topic and what it asks (why, what went wrong, compare, what
   changed, which matches, a trend, a value, the report, the schedule, the
   robot now). Only a question the rules cannot place goes to the model
   (one of 250M parameters or more), held by a grammar to four words from
   fixed lists, whose matches are only those logged here.
3. **Tools.** One match's facts on a topic, two matches compared (worse
   first, new code within the first three), which matches had something,
   a measure's trend over the event (judged as Logs › Trends judges it), one
   value's range, a match's report. A match not logged here is said not to
   be, and a fault a match did not have is said not to have happened.
4. **Words.** The answer is first made from the facts alone. If a model is
   downloaded, it is asked to word those facts (one fixed instruction and
   example, which llama-server keeps cached, then the facts and the
   question), and its answer is checked before it is shown: every number
   and time must be in the facts, in the same unit (a count is a count: the
   20 of "20 ms" is not 20 overruns); every match, motor, bus and commit it
   names must be in them; a fault it mentions must be one of theirs, one
   they have must not be denied, and one they deny must not be claimed; a
   time must go with its own event, a temperature with its own motor; it
   gives no cause or conclusion the facts do not; and it carries the first
   fact's match, number, time and name. Anything else, or no answer in its
   time (30 to 60 s by size), and the answer made from the facts is shown.
   Esc while it words shows that one at once.

Under each answer a line says what it rests on ("from the log of Q14"), and
whether a model worded it and the check passed. Asked about something that
is not the robot, the model answers from what it knows, said to be that;
with no model, the Assistant says what offline answers are.

**Memory.** Nothing is kept between questions: the sheets on the card are
the index, read again for each question (16 at most) and let go once it is
answered. Measured in the tests: a 26 MB match log is read at a peak of
0.3 MB of heap, and a question over 16 sheets takes 1.2 MB at its peak; 0
bytes are left after either. The model's server is the on-device model's,
started and stopped by Settings › On-device model; offline answers make one
request to it per question (two if the rules cannot place it) and hold
nothing open.

**Evaluated.** `scripts/offline-eval.sh fetch` puts llama.cpp's
`llama-server` (b8117, the image's) and ten small models (135M to 1.5B)
in a folder outside the repository; `scripts/offline-eval.sh run` asks
each of them 40 pit questions, and 26 more asked other ways, about an
event of made-up match logs with faults put in at known times
(`offline::eval`, `--offline-eval` in the simulator). The answers made from
the facts alone are right for all of them (a test holds them to it). Run
against nine models (November 2026, b8117 on a PC): every answer shown was
right for every model, on both sets; a model's wording passed the check for
15–45% of the questions (the rest showed the facts' answer), and the check
caught something made up in 8–61% of drafts. The rules routed all 40
questions and 23 of the 26 asked other ways; the models, held by the
grammar, 8–45%, so the rules stay first. Gemma 3 270M made up least of the
models that fit beside the shell (10% of drafts) and its wording was shown
a third of the time; Qwen3.5 0.8B crashed this llama-server.

## Browse

Browse (Home, just before the Assistant) is the web read for you, with the
Assistant's key. Type an **address** and the service reads the page and gives
it back as clean text: its title, its sections, and the links worth
following, along the bottom. Type a **question** and it searches and
answers, with the pages it used as the links. An empty page offers five
places to start (The Blue Alliance, the WPILib documentation, Chief Delphi,
the FRC Q&A and FIRST's news).

Keyboard first: typing goes to the address bar, Enter goes; Up and Down
scroll the page with the same glide as every list; Left and Right choose a
link, Enter follows it; Backspace or Esc goes back a page (the last twelve
are kept), and Tab types afresh. Each page is a conversation of its own, so
following links does not pile up what each page cost, and the address goes
in the question itself, which is what lets Claude's `web_fetch` read it.
The on-device model has no web, so Browse needs an OpenAI or Claude key.

## Rulebook

Rulebook (Home, after Browse) is FIRST's game manual on the handheld, for
events where the Wi-Fi is bad. The manual is not in the image: on first open
the handheld downloads FIRST's own HTML edition of the 2026 manual (REBUILT,
about 1.2 MB, from `firstfrc.blob.core.windows.net`), reads it into its
sections and rules (IDs, headlines, violations, blue boxes, tables) in well
under a second, and keeps a compact index in `/data/rulebook/`. Online, it
asks FIRST every six hours whether the file changed (a few hundred bytes);
when a team update revises it, it downloads it again and Manual › What
changed lists the rules changed, new and removed.

Its chapters to read, at every text size; a rule's ID typed anywhere jumps to
it ("G101", or "R2" for the rules it begins); `b` bookmarks a rule. Search is
an inverted index with BM25 ranking, the matches marked; its dictionary is
read on the first search and each word's postings from the card as needed.
Ask answers a plain question from the rules the search finds: Claude (with
its key, online) or the on-device model (offline, given as much of the rules
as its 2048-token context holds), citing rule IDs, with the rules shown under
the answer and a reminder that the head referee has the final word. FIRST's
Q&A is not included: it now needs a FIRST account to read.

## On-device model

A small language model that runs on the handheld itself, with no network
and no key: for the Assistant app when it is chosen there, and for `ai` in
the Terminal. Settings › On-device model lists three, named for what each
is for. Enter downloads one, uses one already downloaded, and asks the one
in use a question; d twice removes one (or stops its download, which
carries on from where it was next time). Above the list is what the focused
one is, as measured: its pace, its size and what it is like. The one in use
says whether it is loaded and the memory it holds, and u unloads it now.

| | Model | File | Writes | Reads | First word, 300-token log | Memory | Checks |
|---|---|---|---|---|---|---|---|
| Fastest | SmolLM2 135M, 4-bit | 92 MB | 11.0 tokens/s | 19.8 tokens/s | 15 s | 165 MB | 9 of 25 |
| Balanced (default) | LFM2.5 230M, 4-bit | 149 MB | 8.1 tokens/s | 16.2 tokens/s | 19 s | 210 MB | 17 of 25 |
| Smartest | LFM2.5 350M, 4-bit | 219 MB | 5.9 tokens/s | 9.5 tokens/s | 32 s | 280 MB | 15 of 25 |

Measured on the handheld (llama.cpp b8117, three threads, as it is run
here); "Memory" is llama-server's resident memory at its largest while
answering; "Checks" is a fixed check of 25 about a robot's match log
(below). They are GGUF files pinned in `userland/crates/localmodel` by
size and SHA-256: SmolLM2 (Hugging Face, Apache-2.0, quantised by
bartowski) and LFM2.5 (Liquid AI, LFM Open License v1.0, free for anyone
under US$10 million a year in revenue, which a team is; quantised by
Liquid). None is in the image: one is downloaded when asked for, over HTTPS
with curl, to `/data/models`, carrying on after a dropped connection, and
kept only if its sum checks out. Be honest about them: they are quick and
offline, fine for short answers, wording and pulling facts out of text they
are given, often wrong about anything they are not given, and they have
none of the assistant's tools (they cannot see the robot or run Actions).
0.5.4's two (SmolLM2 135M at 8 bits, which is no better than at 4, and
SmolLM2 360M) are taken off the card when the page opens; a handheld that
had chosen the 135M still has it chosen.
So for the robot they only word facts worked out for them, and every word
is checked (*Offline answers*).

**How they were chosen.** From a survey of small instruct models (late
2026, each checked on Hugging Face), nine were run on the handheld at
several quantisations: SmolLM2 135M and 360M, LFM2.5 230M and 350M, Granite
4.0 H 350M, MNN-Pocket 0.3B, Gemma 3 270M, and the bigger Qwen3 0.6B and
LFM2 700M. For each: reading and writing speed at two, three and four
threads, memory, heat, the shell's frame times beside it, and the checks:
ten questions about a match log (the score, the lowest voltage and when,
which motor overheated and its CAN ID…), ten harder ones (by how much they
lost, how long the climb took, the seconds between two faults…), a JSON
summary asked for in words and held to a schema, and two tool calls through
llama-server's own `tools`, all at temperature 0, scored the same way. Also
timed: the offline log analysis's shape, the log kept and about 100 fresh
tokens of facts and a question each time, up to 120 written (LFM2.5 230M
14 s a question, SmolLM2 18 s, LFM2.5 350M 20 s, Gemma 17 s).

- LFM2.5 230M is the default: the best on the checks, both tool calls
  right, the quickest at the log analysis's questions, in 210 MB.
- SmolLM2 135M is the fastest writer, and at 4 bits as right as at 8 (and
  48 MB lighter); it makes things up most.
- LFM2.5 350M is the largest that fits with room to spare, the best of
  these on Liquid's own instruction-following test (77 against 72), level
  with the 230M on these checks and slower.
- Not offered: Gemma 3 270M (its answers keep closest to the facts given,
  but it holds 363 MB while answering, more than fits with room to spare,
  writes slowly through its 262,000-word vocabulary, and scored 11 of 25 at
  8 bits); Granite 4.0 H 350M (359 MB, 7 of 15); MNN-Pocket 0.3B (slower
  than LFM2.5 230M and behind it); SmolLM2 360M; Qwen3 0.6B and LFM2 700M,
  whose 382 and 446 MB files leave no room: with zram on they load, but
  write 0.3 tokens a second while the shell is swapped out.

What the A53 can do sets the rules. Without a dot-product instruction,
reading is bound by arithmetic (2 to 3 billion multiply-adds a second on
three cores) and writing by memory, so the pace follows the model's size,
and a model of 500 MB or more (Qwen3.5 0.8B, Gemma 3 1B, Llama 3.2 1B,
LFM2.5 1.2B) would read a 300-token question for over a minute where it
fits at all. 4-bit files read as fast as 8-bit ones here and write faster
(less to move), in half the memory.

**How it runs.** llama.cpp's `llama-server` (Buildroot's `llama-cpp`,
b8117), on 127.0.0.1:8088, one conversation at a time, by these rules:

- Nothing runs until a question needs it: never at boot, never because a
  page is open.
- Two minutes after its last question or answer it is stopped, and all its
  memory comes back (measured: 372 MB free before, 186 MB held loaded, 371
  MB free after). Two minutes because a follow-up in that time is answered
  at once, while starting again costs about 10 s (9.6 s for LFM2.5 230M off
  the card, 13 s for the 350M), little beside the 20 to 35 s a question
  with a log in it takes to read.
- When nobody is looking (the screen off, StandBy's faces, locked) it is
  stopped within a second, or straight after the answer it is writing.
- An answer given up on (Esc, or leaving the Assistant while it writes)
  stops at once: the Assistant's request is cut, and llama-server stops
  writing when its asker goes (measured: from three cores' work to none
  within half a second).
- Loaded and waiting it uses no processor time (measured: 0.05% over
  20 s, after an answer as before one).
- It never needs swap. Only models that fit in RAM with the shell's 30 MB
  and 100 MB to spare are offered; one is started only with its memory and
  100 MB more free now (MemAvailable, which counts no swap), else it says
  what to close; one waiting gives its memory back at once when less than
  60 MB is free; and the kernel kills it first should memory run out
  (`oom_score_adj` 800, set before it maps a byte).
- Every thread of it runs at nice 10 from its first instruction, on three
  of the four cores: with all three working, a 60 Hz task at the shell's
  priority missed no frames (p99 under 11 ms). Four threads read 21%
  faster but reached 80 °C, where the firmware lowers the clock of
  everything, within 50 s, and wrote no faster; two stay at 71 °C but are
  a third slower.
- Hot, it waits: at 78 °C it is held still until the processor is back to
  72 °C (seconds), so the firmware never has to slow the shell. Three
  threads writing without a pause reach 78 °C after about two minutes;
  answers are held to 512 tokens (the Assistant asks for at most 400).
- Memory: an 8-bit attention cache with flash attention (16-bit was slower
  and larger), batches of 64 (as fast as 512, 25 MB less working space),
  the model mapped from the card, and none of llama-server's copies of
  earlier conversations (`--cache-ram 0`; it would otherwise keep up to
  8 GB).

For JSON, ask with a schema (`localmodel::chat_body_json`): llama-server's
grammar holds the answer to it, so it always parses (the values are still
the model's). LFM2.5's tool calls come back as OpenAI-style `tool_calls`.
LFM2.5 is a hybrid model, and llama-server can only take it back to a point
it saved, which batches of 64 put 64 tokens before each question's end: a
second question about the same log is answered in 5 s rather than 18
(measured, LFM2.5 230M). Every other llama.cpp tool is taken out of the
image (41 MB).

**Built for this processor.** ggml chooses its kernels when it is compiled,
so `os/package/llama-cpp-catalyst` pins it: no native guessing,
`-march=armv8-a+crc`, one CPU build, no OpenMP runtime, no downloads of its
own. The CM0's A53 has no dot product, int8 matrix, fp16 arithmetic, crypto
or LSE instructions (the emulator's does, so a wrong build would pass there);
a scan of llama-server and its libraries finds none of the first four, and
the few LSE atomics are GCC's outline helpers, each behind its run-time
check.

### Offline dictation

Speech written down on the handheld with no key and no internet: OpenAI's
Whisper (tiny.en, English) through whisper.cpp's `whisper-server` (v1.9.5,
`os/package/whisper-cpp`, 2 MB, its own ggml linked in so that it never
meets llama.cpp's libraries). Settings › Offline dictation downloads the
model (`ggml-tiny.en-q8_0.bin`, 44 MB, MIT) to `/data/models` as the
on-device model is downloaded, tries it (espeak says a sentence, Whisper
writes it down, timed), unloads it (u) and removes it (d twice). The shell
asks it through `userland/apps/shell/src/whisper_local.rs` (`ready`,
`transcribe`, `cancel`, `stop`), by the on-device model's rules: started
only when speech needs writing down, on 127.0.0.1:8089, three threads at
nice 10 under SCHED_BATCH, stopped a minute after its last use or when the
screen goes off, started only with 180 MB free, and first to give way when
memory runs short or the on-device model needs the room.

Whisper encodes a 30 s window however short the speech; each request asks
for the speech's length plus 2.6 s, at least 6.4 s (`audio_ctx`), which on
74 LibriSpeech clips and JFK's was as right as the whole window (9.6% of
words wrong against 9.4%) for a third of the work. Two patches of ours:
`max_tokens` per request (each decode held to 8 tokens a second of speech),
and flash attention over exactly the audio encoded (upstream reads up to
255 positions past it, left by earlier requests, and wrote the same clip
differently from one request to the next). The 8-bit model rather than the
5-bit one, which took a quarter longer and got 10.9% of words wrong (the
16-bit original: 9.4%). Measured on a PC (three threads): 44 ms for 2 s of
speech, 59 ms for 5 s, 110 ms for 10 s, about 100 MB resident. On the
handheld, estimated from how much slower its cores run the same ggml (63
times, by llama.cpp's reading speed on both): about 3 s for a 4 s sentence
once loaded, a second or two more to load. Not yet measured on a
CardputerZero: Settings › Offline dictation's try says how long it took.
`catalyst-shell --dictation-shots <dir>` renders the page at each text size.

## ai in the Terminal

`ai` is the assistant for a shell, using the same keys and choices as the
Assistant app (Settings › Keys; Tab › Effort there), or the on-device model
with `--local` (and when no key is set):

```
ai what does a brownout do to the robot
ai cmd find the ten biggest files in /data
dmesg | tail -n 30 | ai explain
```

- `ai <question>` answers in plain text, wrapped to the terminal (53 columns
  on the handheld).
- `ai cmd <what you want>` proposes one BusyBox command and a line on what it
  does, and runs it only after a `y`; one that could delete or change things
  (rm, dd, mkfs, a redirect into a file, kill, reboot, git push, `sed -i`,
  `find -delete`…) needs `yes` typed out. The answer is read from the
  terminal itself, so piping into `ai` cannot answer for you. It needs a key:
  held to a strict answer shape, the on-device model still made commands up
  (`print_current_date`), so it is not asked for them.
- `… | ai explain [question]` explains output or an error (its last 12,000
  characters).

Keys reach curl through a file only root can read, removed straight after,
never on its command line; requests are the Assistant's (OpenAI's Responses
API with `store: false`, Claude's Messages API with server-side fallback).
`--cloud` uses a key even with the model downloaded.

## Actions

Actions keeps shell commands under a name, run with one key in a terminal of
their own. The team's own come first, then **26 built-in** ones for the robot
(ping, its agent, the logs on it, a trace, its name), the network (Wi-Fi link
and networks, Ethernet, addresses, routes, name servers, the internet) and
the handheld (disk, memory, processes, load, clock, temperature, speed,
services, USB and I2C devices, the kernel's messages and the system log),
plus restarting Wi-Fi or the handheld. Built-in ones stay as they are; **e**
on one keeps a copy to change. `{robot}` and `{team}` are filled in when one
runs.

Whether the assistant must ask before running one is worked out from the
command: anything not known to only look (an unknown program or script,
ssh, git, gradle, a redirect into a file, curl sending data) is critical.
Each command's editor can say otherwise (auto, asks first, runs it); that
choice is kept in `commands-ask`, apart from the list, so an older shell
still reads the list after an update is rolled back.

## USB to a computer

Settings › USB chooses what the handheld is to a computer its USB-C port is
plugged into, kept across restarts (`catalyst-usb`, the kernel's USB gadget
framework on the dwc2 controller):

- **Charging only**, the default.
- **Serial console**: a serial port with a login on it (`/dev/ttyGS0` on the
  handheld; `screen`, PuTTY or `picocom` on the computer). The login is root's,
  which has no password, as on the Grove port's serial console.
- **Network**: a network adapter (CDC NCM, which Windows 10 and 11, macOS and
  Linux all drive themselves). The handheld is 192.168.7.1 and gives the
  computer 192.168.7.2, with no route or DNS, so the computer's own internet
  stays as it was; SSH and the setup page are reachable there.
- **Drive of logs**: a read-only drive holding the match logs as they were
  when it was made; choosing it again brings it up to date.

The page says whether a computer has it. The CardputerZero's USB switch
chooses where the CM0's one USB port goes, according to M5Stack's guide. To
the left, it goes straight to USB-C2, for these modes. To the right, it goes
to the internal hub, which carries the USB-A port, USB-C1 and the Ethernet
chip, so the robot's cable needs the switch to the right. Not yet checked on
a CardputerZero: whether its USB-C port takes the device role when plugged
into a computer.

## Command-line tools

From the Terminal (and over SSH): Python 3 (with zlib, ssl, readline,
curses, sqlite3, xml and the xz and bzip2 archives), vim (with its syntax
files) and nano, htop, tmux, rsync, jq, strace, i2c-tools, picocom for serial
ports, and Dropbear's SSH client (`dbclient`, with `dropbearkey`), beside
BusyBox's own small tools and git; and `catalyst-clip`, the handheld's
clipboard for scripts (see *Clipboard and quick capture*). Nothing of them runs until called;
together they take about 50 MB. Since 0.4.0 each system partition is 1 GB
(it was 160 MB, 18 MB of it spare): about 830 MB is free for more.

## Updates, over the air

`catalyst-update` updates the handheld the way Android does, with two
systems on the card:

| Partition | |
| --- | --- |
| 1 boot (FAT, 128 MB) | the firmware, `config.txt`, and each system's kernel, device trees and overlays in its own folder (`slot-a/`, `slot-b/`) |
| 2 system A, 3 system B (ext4, 1 GB each) | one runs (read-only); the other takes the next update |
| 4 data (ext4) | settings, logs, keys, downloads; grows to fill the card (4 KB blocks, an inode per 64 KB, room in its tables to grow online to 256 GB) |

A card flashed before 0.4.0 has 160 MB system partitions, too small for
0.4.0's systems: its updater says so before downloading anything, and the
card is flashed afresh.

- **Found.** Once a day when online (and from Settings › System update ›
  Check now) it looks for the newest release on its channel, *stable* or
  *nightly*, and checks the release's manifest against the Ed25519 key built
  into the image. Nothing unsigned, or signed by another key, is installed.
- **Installed in the background** while the handheld is used: a patch from
  the version running (only the 64 KB blocks that changed, typically a few
  megabytes) or the whole system, written into the system not running, read
  back and checked against the release's hash, and its kernel put in that
  system's folder on the boot partition. Downloads resume where they
  stopped. It waits for a charger below 25% battery.
- **Tried once.** "Restart to update" (or overnight, at three in the morning
  when nobody is using it, if chosen) restarts with `reboot "0 tryboot"`: the
  firmware starts the new system for that one boot only (`config.txt`'s
  `[tryboot]` section). Once the shell has been up for 15 seconds the new
  system is made the one that starts. If it panics (`panic=10`), hangs (the
  watchdog), or its shell never comes up (three minutes), the next start is
  the old system, which says the update did not take.
- **Seen.** Settings › System update shows where it stands with a progress
  bar, the next step, what is new, the channel, and the two choices
  (download automatically, restart overnight); the island says when an
  update is available, ready, done, or did not take. Apps update apart from
  the system, through the catalogue.

**Update logs.** What changed is written once, in `os/CHANGELOG.md`, and
read in three places:

- **Before installing.** Settings › System update › *What's new in 0.4.1*
  (with how many changes) opens the update's own notes, carried in its
  signed manifest: the version large, then its changes on a card for each
  heading. F and X scroll, Pg Up and Pg Dn a page at a time; Enter downloads
  and installs it (or restarts into it, once it is written).
- **Once, after it takes.** When an update has been kept (the new system's
  shell came up), its notes slide in over Home, once, the next time Home is
  at rest. Never on a first start, a card flashed afresh, or an update that
  did not take. (`whats-new=` in `/data/update/prefs` remembers which
  version's were shown.)
- **Any time.** About › Update history lists every version, newest first,
  from the copy of the changelog the image carries
  (`/usr/share/catalyst/changelog.md`), so it works offline; Z and C turn
  from one version's notes to the next.

To write a release's notes, add a section at the top of `os/CHANGELOG.md`
before running `scripts/release.sh`:

```markdown
## 0.4.2 · 28 Nov 2026

### New
- One line for each change, in plain words.

### Fixed
- What works now that did not.
```

`## <version>` starts a section (the date after `·` is optional); `### `
headings group its lines; each change is a `- ` line, wrapped on the panel,
so keep it to a sentence or two. The script puts the section for the version
it makes (a nightly takes its base version's) into the manifest and onto the
release's GitHub page, and stops if there is none; `--notes` replaces it.

Releases are made on this PC by `scripts/release.sh` (stable, tagged
`v<os/VERSION>`; or nightly, a pre-release) and published to the GitHub
repository's releases with `--publish`: the system and its patches, the
signed manifest, the card image, its Raspberry Pi Imager listing, the
Windows flasher and the packed simulator. The signing key is made on the first run and kept in
`~/catalyst-linux-build/keys` (back it up: handhelds only take updates signed
with it). `scripts/schedule-nightly.ps1` makes Windows run it every night.

## Flashing a card

**Catalyst Flasher** (`catalyst-flasher.exe`, attached to every release):
three steps, left to right. The system (the newest stable or nightly
release, or an image file dropped on the flasher's icon), the card (only
removable SD and USB drives are offered, never a disk the PC starts from),
and Flash, pressed twice. It downloads the image and checks it against the
release's hash, asks for Administrator, writes the card with the partition
table last (so Windows cannot mount half a card), reads every byte back, and
says when the card is ready. `catalyst-flasher --shot DIR` renders its screens.

**Raspberry Pi Imager** lists Catalyst Linux too, from the release's listing:

```powershell
rpi-imager --repo https://github.com/TomAs-1226/CatalystLinux/releases/latest/download/os_list_catalyst.json
```

## When the handheld will not show anything

The system on the card keeps the version before it in a second slot, and a
handheld that will not start its new system goes back to the old one by
itself. When it starts but shows nothing (as a loose display cable does:
the backlight on, no picture, on any card), these work from any computer
with a card reader. The card's small FAT partition (the boot drive) is all
they touch; never let the computer format the others.

- **Get a console back.** Put an empty file named `catalyst-recovery.txt` on
  the boot drive and start the handheld. It turns the Grove port's console
  and the USB serial console (USB-C2, the switch on its side) back on, copies
  its logs to `catalyst-logs/` on the boot drive (the shell's log and the
  start's before it, the kernel's messages, the update's state and the
  settings), and removes the file.
- **Start the other system.** In `config.txt`, the last lines say which slot
  starts: under `[all]`, change `os_prefix=slot-a/` to `slot-b/` (or the
  other way round). Every update installs into the slot not in use, so the
  other is the version before.
- **Read the logs.** The shell's log is `/data/catalyst/shell.log`, and the
  start before's is `shell.prev.log` beside it.

## Build the SD card image

Inside WSL (Ubuntu), nothing needs root:

```bash
bash scripts/wsl-setup.sh               # once: Buildroot, Rust
bash scripts/build-image.sh toolchain   # once: Buildroot's cross compiler, which the shell links with
bash scripts/build-shell.sh             # cross-compile catalyst-shell and catalyst-update for the CM0
bash scripts/build-image.sh             # about an hour the first time
bash scripts/build-kernel.sh            # only after changing the kernel configuration
```

The image is `~/catalyst-linux-build/output/images/sdcard.img`. These check
it without a device:

```bash
bash scripts/inspect-image.sh        # boot files, drivers, services, libraries, sizes
bash scripts/test-image-services.sh  # first-boot partition growth and its retries, the network address rule
sh scripts/test-catalyst-time.sh     # the clock set from the network, with stand-ins for ntpd and hwclock
bash scripts/test-arm.sh             # the shell's, renderer's and updater's tests as the ARM build
bash scripts/wsl-qemu.sh             # once: fetch the machine emulator
python3 scripts/vm.py --tour shots/vm  # boot the image, measure it, drive the UI
```

`vm.py` boots the image's own kernel, device tree and root filesystem, goes
through the first boot's restart (which grows `/data`), reports memory and
what is running, and then drives the real ARM shell from an emulated USB
keyboard: the start animation skipped with a key, setup put off (and that
remembered), an app in the terminal, an app that takes the screen, Esc held
to leave it, the control centre, keys typed into a real shell, and at the end
that no program is left behind as a zombie. Then a system update through the
real partitions: a release made from the image itself and served from the
PC is found, its signature checked, written into system B, read back, and
the boot partition set to try it. The firmware's framebuffer, set to
320 × 170, stands in for the panel.

The shell's own tests include one that drives every screen with thousands of
random keys at random frame times, with robots coming and going and settings
changing, as a debug build so that an integer overflow fails it too.

## State

Working and checked on a PC: the spring engine (tests against Apple's
documented values), the renderer, the shell and its screens against a scripted
robot, the NT4 client against a scripted NT4 server, the Catalyst Agent client
and the log puller against the real agent script (with the new log routes),
the log reader against a generated match, the ARM build of the shell under
user-mode emulation, the image's first-boot scripts under emulation, and the
image booted whole in a machine emulator: its services, its first-boot
restart, its memory, and the shell drawing and taking keys on its kernel.
The GPU path is checked through the image's own Mesa under user-mode
emulation, with the software renderer standing in for the VideoCore. System
updates are checked end to end on files (found, patched, tried, kept, rolled
back, a wrong key refused) and installed through the real partitions in the
machine emulator; NEON against the plain code, bit for bit, on the ARM build.

Not yet checked: anything on a real CardputerZero (the panel and how fast it
takes frames, the GPU on a real VideoCore and whether reading its frames back
costs less than drawing them, the firmware's one-time try of an updated
system (the emulator starts kernels itself), the flasher writing a real card
(its writing and reading back are tested on a file), the keyboard (Sym's
symbols and Fn's keys are mapped from the driver's keymap, not yet pressed),
the clock set from the network and kept in the clock chip, Ethernet, Wi-Fi, the fuel gauge,
idle memory with the board's drivers at work, what the power savings measure
in milliamps, the panel waking from its sleep, the keyboard's lights borrowed,
the infrared LED and receiver, the motion sensor and compass and their axes),
the NT4 client against a real
Systemcore, the log reader against a log from a real robot, the schedule
against the live Blue Alliance and Nexus services, setup from a computer over
a real network, and the catalogue against its release (which is not
published yet; its packing and signing are tested end to end, its install
path with a stand-in download). Not yet
built: the agent's machine pages (CPU, CAN buses, cameras), audio. (The
camera and the assistant, which reads the match logs, came later.)

## Roadmap

Added since, not yet built:

- For the robot: alerts (rules that watch the robot and flag it on the
  island with a tone). The link stays read-only: a tuner that writes to the
  robot was offered and not chosen.
- For the pit: QR codes for a match summary or an address.
- For development: an HTTP tester; a hex viewer and programmer's calculator;
  a serial plotter.
- For the system: sounds on the speaker, with a mute switch in the control
  centre; a lock screen with a PIN.

Built since: the post-match report, the code version check, the event
schedule, search, the app catalogue, git, the glance page's cards, first-boot
setup (on the handheld or from a computer) and the start animation; then the
themes and looks, Home's arrangement, clock, island and greeting, the
personal start, the new motion, and the GPU; then the recent apps (an app
switcher), screenshots, standby and power saving, the system monitor, the
network toolkit with the robot finder, the SSH client and serial console,
saved commands, the AprilTag reader, USB to a computer, the command-line
tools, live graphs, the pit checklist and match timer, and match trends; then
(0.4.0) deep standby, the battery saver, low-battery care and the Battery page,
the lower-voltage option, the keyboard's lights for notices and warnings, 1 GB
system slots, the universal remote, the Level, the Compass and lift to wake,
the keyboard lesson, the handheld's name and time zone, and the hardware check.

## Third-party pieces

Google Sans Flex and Google Sans Code (SIL OFL 1.1) and Material Symbols
(Apache 2.0) are vendored under `userland/assets` with their licences; the
fonts built into the shell are subsets of them. The board drivers come from
`m5stack/m5stack-linux-dtoverlays` (GPL-2.0) at build time. The BMI270's
program is Bosch's (`bmi270_config_file` from the BMI270 Sensor API,
BSD-3-Clause), vendored under `userland/assets/bmi270` with its licence.
Weather's forecasts and place names come from Open-Meteo at run time (CC BY
4.0), as does the simulator's captured forecast. The Camera's photos are
written by libjpeg-turbo (IJG, BSD-3-Clause and zlib licences) in
`catalyst-camera`. In the shell, QR codes are read by rqrr ((MIT or Apache
2.0) and ISC) and photos are decoded by jpeg-decoder (MIT or Apache 2.0). The
simulator alone writes its photos with jpeg-encoder ((MIT or Apache 2.0) and
IJG). Photos' towns come from GeoNames' gazetteer (towns of 5,000 people or
more, CC BY 4.0), cut by `tools/gazetteer/build.py` and carried in the shell
(`userland/assets/gazetteer`, with its licence); positions for it come from
BeaconDB at run time, when the town lookup is turned on.

Four of the catalogue's apps are rebuilt from MIT-licensed apps in M5Stack's
CardputerZero app store, following their rules, levels and algorithms:
Sudoku from sudokuzero (dbrhspyjkf-code), Battleship from Battleship
(yutacar), Typing from taM5CZTyping / key-dash (yuk1-kondo; its English and
code word lists), Orbits from AstroBox (eggfly, kur1k0). Each app's
`LICENSE` carries the original's copyright line beside Catalyst's.

Sound, Bluetooth and Music use, from the image: ALSA's library and tools
(LGPL-2.1 and GPL-2.0), BlueZ (GPL-2.0 and LGPL-2.1), bluez-alsa (MIT),
D-Bus (AFL-2.1 or GPL-2.0), FFmpeg built without its GPL parts (LGPL-2.1),
libopus (BSD-3-Clause), QuickJS (MIT) and yt-dlp's release (Unlicense, with
astring (MIT) and meriyah (ISC) inside). The codec, amplifier and machine
drivers are M5Stack's (GPL-2.0), with our patches. The shell signs YouTube
requests with sha1 (RustCrypto, MIT or Apache 2.0); catalyst-play decodes
with symphonia (MPL-2.0); album covers are written with jpeg-encoder (MIT or
Apache 2.0).
