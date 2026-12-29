# Catalyst Arc M0 firmware

Real-time firmware for the Cortex-M0 in the Catalyst Arc's RK3506G2 (3x Cortex-A7 running Linux, plus
1x Cortex-M0), and the Linux module that loads it. Phase 1 has the M0 doing timing, quadrature encoders,
heartbeat and status. The IMU and CAN stay on Linux (see "Peripheral ownership").

The wire protocol is in `docs/m0-realtime-design.md` §2, and the A7 side of it is
`userland/crates/m0-link`. Loading and the memory map are in `os/board/catalyst-arc/m0-firmware.md`.

## Sources and licences

| What | Where | Version / commit | Licence |
| --- | --- | --- | --- |
| RT-Thread (kernel only: `src/`, `include/`, `libcpu/arm/cortex-m0/`) | https://github.com/RT-Thread/rt-thread | v5.2.2, `ddf52e2cdd977f14fc04035c88672ac204aec713` | Apache-2.0 |
| rpmsg-lite (remote side) | https://github.com/nxp-mcuxpresso/rpmsg-lite | v5.6.0, `c0c56dc4e7cf09586196daee41f909e39a948f98` | BSD-3-Clause |
| Arm GNU Toolchain (arm-none-eabi) | Buildroot `host-arm-gnu-toolchain` | 13.2.rel1 | GPL (tools only) |
| This directory | | | see each file's SPDX line: Apache-2.0 (firmware), MIT (protocol code, tests, `m0ctl`), GPL-2.0-only (Linux module), GPL-2.0-only OR MIT (`include/catalyst_m0_abi.h`) |

Rockchip has published no RT-Thread BSP or HAL for the RK3506's M0. `bsp/` is therefore a minimal BSP
written for this project, covering the vector table, startup, SysTick, TIMER5, the mailbox and GPIO input.
The register facts behind it were taken from openly licensed sources:

- Linux: `drivers/rpmsg/rockchip_rpmsg_mbox.c` and `drivers/mailbox/rockchip-mailbox.c` give the mailbox
  registers and the rpmsg handshake. `drivers/clk/rockchip/clk-rk3506.c`, the RK3506 dtsi files and
  `include/linux/rockchip/rockchip_sip.h` give the clocks, timers and the `SIP_MCU_CFG` SMC.
- Rockchip's BSD-3 `rk3506.h` HAL register header and nvitya/rk3506-mcu (BSD-2, `606d6045`) were used to
  cross-check addresses. Facts only; no code was copied.

Both sources are fetched at build time and pinned by commit. Nothing downloaded is committed.
`build.sh` makes a sparse, depth-1 git checkout. The Buildroot package uses the GitHub archives instead,
checked against `os/package/catalyst-arc-m0/catalyst-arc-m0.hash`. The RT-Thread archive is about
480 MiB, because it holds every BSP. Only the three directories listed above are unpacked.

## Layout

```
include/catalyst_m0_abi.h   memory map, image_info and status-page layout (shared with the Linux module)
bsp/                        startup + vector table, board/time base/SysTick, mailbox, tiny libc
app/proto.[ch]              frame codec: CRC-16/CCITT-FALSE, encode/decode, payload pack/unpack (MIT)
app/enc.[ch]                quadrature decoder and speed estimate (MIT)
app/app.c                   acquisition thread, commands, telemetry, software watchdog
app/link.c                  rpmsg-lite link: handshake, endpoint, inbox, transmit queue
rpmsg/                      rpmsg-lite config and platform port (mailbox notify)
rtconfig.h, link.ld         RT-Thread configuration; linker script (32 KiB at address 0)
tools/mkimage.py            .data shadow, pad to 32 KiB, image size + CRC-32 into image_info
tools/m0ctl.c               Linux test tool: ping, time sync, watch frames
linux/catalyst-arc-m0.c     the loader (platform driver for DT "catalyst,arc-m0")
tests/                      host tests (C) and the cross-check against m0-link (Rust)
```

## Memory map

| Address | Size | What |
| --- | --- | --- |
| SRAM 0xfff84000 (M0 address 0) | 32 KiB | Image: vectors, `image_info` at 0xC0, code, data, bss, stacks. Linked at 0. The loader maps M0 address 0 there with the SMC `SIP_MCU_CFG` (0x82000028). |
| DDR 0x07c00000 | 2x 32 KiB | rpmsg vrings: Linux's rx ring = the M0's tx ring, then the M0's rx ring at +0x8000. |
| DDR 0x07c10000 | 4 KiB | Status page (`struct catm0_status`): state, heartbeat, counters, fault record, log ring. |
| DDR 0x07c20000 | 256 KiB | rpmsg message buffers (Linux's DMA pool; the M0 follows the descriptors). |

The image is 32 KiB exactly. `.data` is restored from a shadow copy at every reset, so a reset alone
restarts the firmware cleanly.

## Design

- **Boot**: `Reset_Handler` restores `.data`, clears `.bss` and enters `rtthread_startup()`. The board
  sets up the time base (TIMER0 channel 5, free-running at 24 MHz) and measures the core clock against it
  over 20 ms. SysTick runs at 20 kHz and every 20th interrupt is RT-Thread's 1 kHz tick.
- **Threads** (static, no heap):
  - The acquisition thread runs at priority 2 on a 1 kHz `rt_thread_delay_until`. It stamps each cycle in µs
    and counts cycles more than 500 µs late. It reports encoders, sends telemetry at `telemetry_hz`
    (default 10) and keeps a once-a-second CPU-load figure.
  - The link thread runs at priority 3 and owns rpmsg-lite, the mailbox, commands and the transmit queue.
  - The idle hook samples encoders, accounts idle time and wakes the link thread when a mailbox message is
    pending.
- **Link**: the M0 polls; it takes no interrupts besides SysTick/PendSV.
  1. Linux's first kick (mailbox 3 A2B, cmd 3, data `0x524D5347`) brings up rpmsg-lite as the remote.
  2. The firmware then announces the endpoint `rpmsg-raw` at address 30, and Linux creates `/dev/rpmsgN`.
  3. The firmware sends nothing until the A7 has sent a frame, because that is how it learns the A7's
     address.
  4. If the A7 is silent for 3 s, the firmware stops producing and drops its queue. The next frame resumes it.
  5. Frame `seq` is assigned when a frame leaves, so it has no gaps unless Linux drops frames.
- **Encoders**: four quadrature inputs on DI1..DI8 = GPIO0 bits (A/B): enc0 21/20, enc1 19/18, enc2 17/16,
  enc3 15/14. They are read from GPIO0 `EXT_PORT`, sampled at 20 kHz in SysTick plus in idle, and decoded
  x4 through a transition table.
  - A step where both phases change at once counts as illegal and goes into `overrun`.
  - `ENCODER_TICK` is sent on change, or every 100 ms as a keepalive.
  - `period_us` is the time taken by the last full cycle (4 edges in the same direction).
  - Encoders are enabled only by `START_ACQ`.
- **Commands**:

  | Command | What the firmware does |
  | --- | --- |
  | `CONFIG` | Validated; an invalid one gets ACK 1 plus `ERROR 0x05`. |
  | `START_ACQ` | Encoder bit set: starts the encoders. IMU (with `imu_hz` ≠ 0xFF), CAN or another source: ACK 2 ("unsupported"), and the encoders still start if requested. |
  | `STOP` | Stops acquisition. |
  | `PING` | Answered with `TELEMETRY`. |
  | `TIME_SYNC` | Answered with `TIME_SYNC_RESP`, stamped at the moment it is sent. The link thread polls every 1 ms, so the reply can come up to about 1 ms late, but its timestamp is right. |
  | Anything M0→A7 | `ERROR 0xFF` sub 2. |
- **Watchdog**: the hardware watchdogs WDT0/WDT1 are never touched, because their reset takes the whole SoC.
  - **Stall**: a software watchdog in SysTick checks that the acquisition thread beats at least every
    100 ms. When it doesn't, the state goes to `STALLED` and one `ERROR 0x06` is sent with the silent time.
    The state clears itself on recovery.
  - **HardFault**: pc/lr/psr/ipsr are recorded in the status page, the state goes to `FAULT` and the core
    parks. It does not reset itself.
  - **A7 side**: no `TELEMETRY` within about 1 s means the M0 is not there; fall back to Linux sensing.
    `restart` in sysfs is experimental.
- **Status page**: the loader writes `timer_hz` and `hclk_hz` into it; the firmware writes everything else,
  plus `rt_kprintf` output into a log ring. Linux can read all of it without rpmsg.

## Peripheral ownership (phase 1)

| Peripheral | Owner | Notes |
| --- | --- | --- |
| SPI1 + LSM6DS3TR-C | **Linux** (`st_lsm6dsx`) | The M0 never touches SPI1. To move the IMU later, disable `&spi1` in the DT first and switch both sides in one release. |
| CAN | Linux | Unchanged. |
| GPIO0 (encoder pins) | M0 reads, Linux owns | The M0 only reads `EXT_PORT` and never writes any GPIO0 register. |
| TIMER0 channel 5 | M0 | Linux uses the arch timer. The loader sets the rate (DT `assigned-clock-rates`). |
| Mailbox 0/3, B2A | M0 writes | A2B belongs to Linux. The M0 changes only the B2A trigger-mode bit, write-masked. |
| WDT0/WDT1 | nobody | See Watchdog. |

## Build

On a Linux host. Do not build on Windows.

```sh
firmware/m0/build.sh               # fetch pinned sources if needed, build build/arc-m0.bin
firmware/m0/build.sh --test        # host tests + m0-link cross-check, then the firmware
firmware/m0/build.sh --test-only   # host tests only
```

Environment:

| Variable | Default / meaning |
| --- | --- |
| `CROSS_COMPILE` | Default `arm-none-eabi-`. |
| `OUT` | Default `firmware/m0/build`. |
| `DEPS` | Where the pinned sources are fetched to. Default `firmware/m0/.deps`. |
| `RTTHREAD_DIR`, `RPMSG_LITE_DIR` | Use existing source trees instead of fetching. |
| `HOSTCC` | Compiler for the host tests. |
| `CARGO` | Cargo for the cross-check. |

The build is deterministic. It has no timestamps, and the build id is `catalyst-arc-m0 <version>`.

Result for 1.0.0 on t5810 (Arm GNU Toolchain 13.2.rel1):

| Item | Value |
| --- | --- |
| Image | 32768 bytes |
| Used | 16904 bytes (text 16820, data 84) |
| bss incl. stacks | 15860 bytes |
| Free handler stack | 11088 bytes |
| crc32 | `0xdf14edce` |
| sha256 | `1ef139436c4852c11e9fe4666a92118304e9b8062fb2d1416c3430522d98bc06` |

Building through the fetch path and through the Buildroot-style archive extraction gives the same bytes.

## Tests

`build.sh --test` runs two sets of tests:

- **`tests/test_proto.c`** (with ASan/UBSan) — 111 checks:
  - CRC-16/CCITT-FALSE known answers: `"123456789"` → 0x29B1, empty → 0xFFFF, `"A"` → 0xB915, and incremental.
  - Independent known-answer frames.
  - Encode/decode round trips for every type.
  - Rejection of truncated, bad-magic, bad-version, bad-type, bad-length, bad-CRC and bad-payload frames.
  - The quadrature decoder and its speed estimate.
- **`tests/xcheck`** — 24 checks. A Rust program built against `userland/crates/m0-link` decodes every C
  frame to the expected `Msg` and re-encodes it to identical bytes. `ACK_M0` is decode-only; see below.

This proves the two sides encode identically. `m0ctl` is also compiled with `-Werror`.

## Packaging

`os/package/catalyst-arc-m0` (`BR2_PACKAGE_CATALYST_ARC_M0=y` in `catalyst_arc_defconfig`) does three things:

1. Builds the firmware with `host-arm-gnu-toolchain`, from the pinned archives.
2. Installs it as `/lib/firmware/catalyst/arc-m0.bin`.
3. Builds `catalyst-arc-m0.ko` as a kernel module and installs `/usr/bin/m0ctl`.

`scripts/build-arc-image.sh` copies `firmware/` next to `os/` and `userland/`. The module loads at boot
through its DT modalias (`catalyst-late`).

The DT node `mcu@fff84000` replaces the old `rockchip_amp` node. Only the loader releases the M0, and only
with a valid image, so an image without this package leaves the M0 in reset.

## On-board test procedure

None of this has run on hardware yet. Work through the steps in order; each one says what to look for.

1. **Loaded and running**
   ```sh
   dmesg | grep arc-m0
   ```
   Expect `catalyst/arc-m0.bin: "catalyst-arc-m0 1.0.0", version 1.0.0, crc df14edce` and then
   `M0 running: state waiting-for-rpmsg` (or `linked`), plus the core and timer Hz.
   - `no firmware` → the package is missing.
   - `OP-TEE refused` → the TEE lacks `SIP_MCU_CFG`.
   - `released but silent` → the M0 did not start. Check the SMC mapping and the reset bit.
2. **Status**
   ```sh
   D=/sys/bus/platform/devices/fff84000.mcu
   cat $D/state $D/status $D/log
   ```
   - `heartbeat` must increase between two reads.
   - `core_hz` should be plausible (around 200 MHz). `timer_hz` should be 24000000.
   - `late_cycles` should stay near 0.
   - The log shows `rpmsg: handshake from Linux` and `announced "rpmsg-raw" at address 30`.
   - Without the module's sysfs, `devmem 0x07c10000` must read `0x5453304d` ("M0ST").
3. **rpmsg**
   ```sh
   ls /dev/rpmsg*; cat /sys/class/rpmsg/*/name
   ```
   Expect `rpmsg_ctrl0` plus `rpmsgN` devices named `rpmsg-raw`: the one `catalyst-m0` made through
   `rpmsg_ctrl0` (the handshake needs it: Linux kicks the M0 only when it sends, and nothing is announced
   before that kick), and, once the M0 has announced, the one `rpmsg_char` made for the announcement.
   If none appears, check `dmesg | grep -E 'rpmsg|mailbox'` and `logread | grep catalyst-m0`. The M0's
   `state` stuck at `waiting-for-rpmsg` with `catalyst-m0` running means Linux's kick did not arrive
   (`devmem 0xff293004 32` shows the A2B status bit Linux waits on). `linked` with `a7_addr 0` means the
   M0 never received a frame after announcing; `linked` with the daemon still `handshaking` means its
   answers do not reach Linux: check the mailbox B2A direction.
4. **Frames**
   ```sh
   catalyst-m0 ping 5
   ```
   Round trips through the daemon (TIME_SYNC, matched by echo). `m0ctl` needs the endpoint to itself and
   the M0 answers only the address that spoke last, so stop the daemon first
   (`rc-service catalyst-m0 stop`) before:
   ```sh
   m0ctl ping
   ```
   This prints the round trip and a `TELEMETRY` line with state 0 (idle).
   ```sh
   m0ctl sync 20
   ```
   Round trips should be about 1–2 ms. The offset should be stable to within tens of µs over the
   best-round-trip samples.
5. **Encoders**
   ```sh
   m0ctl watch -e 0x0f -m 2 -t 20
   ```
   Turn an encoder on DI1/DI2 (enc0) by hand. `ENCODER` lines must show `delta`/`pos` following the shaft,
   `dir` flipping with the direction, and `period` shrinking as it speeds up. The summary line must report
   0 bad frames and 0 seq gaps. `overrun` in `TELEMETRY` rising means illegal transitions: noise, or an
   edge rate above the ~5 kHz quadrature cycle rate (20 kHz sampling).
6. **m0-link**: `catalyst-m0` (m0-link's `/dev/rpmsgN` backend) sends the same bytes as `m0ctl` (the xcheck
   proves the codec); `cat /run/catalyst/m0` shows its state, frame counts and last round trip.
7. **Silence**: stop all senders for 5 s. `tx_frames` in `status` stops increasing. The next `m0ctl ping`
   resumes it.
8. **Restart** (experimental):
   ```sh
   echo 1 > $D/restart
   ```
   `heartbeat` restarts from 0. If Linux's rpmsg was already up, the vrings are stale: expect to reboot.

What only the board can prove:

- Linux's support for the SMC.
- The PMU reset bit's default.
- The M0 reaching DDR at 0x07c00000/0x07c10000/0x07c20000 at the same physical addresses.
- TIMER5's direction and clock.
- The core clock.
- The mailbox B2A trigger mode, written from the M0 side.
- The rpmsg handshake and the creation of `/dev/rpmsgN`.
- GPIO0 `EXT_PORT` being readable from the M0.
- The maximum encoder rate.
- Whether the A7 can still reach the SRAM after the SMC.

## Known issues

- **m0-link**: `next_imu` drops non-IMU frames (use `try_recv` to see them).
- **CPU load is a lower bound**: gaps shorter than 50 µs count as idle.
- **`restart` after rpmsg is up** leaves Linux's virtio state stale. Linux sends no new handshake.
