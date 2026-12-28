# arc-jobs

The Catalyst Arc's background job service. The robot program (FrcCatalyst on
the Systemcore) sends a job as JSON on the NetworkTables topic
`/Catalyst/Arc/Jobs/Request`; the Arc runs it on its own cores and answers on
`/Catalyst/Arc/Jobs/Response`. The contract — topics, every job's arguments
and results, errors, limits — is [`docs/arc-jobs-契约.md`](../../../docs/arc-jobs-契约.md).

| Job | What it does |
|---|---|
| `echo` | the payload back, optionally after burning CPU (tests, latency) |
| `path.plan` | a collision-free route from one pose to another (traj-replan's DWA), within 200 ms of compute |
| `ghost.smooth` | the `ghostd rebuild` pipeline on a drive sent with the request |
| `can.health` | per-device rates, silence, duplicate ids, bus load, from a listen-only CAN listener |
| `log.start` / `log.stop` / `log.list` | a black-box recorder: candump of the bus plus ghostd's fused pose, size-capped |
| `sys.status` | uptime, per-core load and frequency, temperatures, memory, disk, versions |

```
NT4 link (nt.rs)  ──Request──▶  pool (pool.rs): bounded queue, N workers pinned to
     ▲                          CATALYST_JOBS_CPUS, deadline per request,
     └──Response/Status/Jobs──  panics caught ──▶ jobs/{path,can,log,sys}.rs
CAN listener thread (receive only) ──▶ sniffer (can.health) + recorder (log.*)
```

## Run

```sh
arc-jobs serve --rio 10.58.5.2 --cpus 2         # what catalyst-arc-jobs starts
arc-jobs call '{"id":1,"job":"sys.status"}'     # one request here, no robot needed
```

On the board the service `catalyst-arc-jobs` starts it once the robot's
address is known (`RIO` in `/data/catalyst/arc-jobs.conf`, or the team in
`/data/catalyst/robot`); see `/etc/catalyst/arc-jobs.conf.example`.

The link is its own NT4 session: `nt4` keeps only each topic's latest value
and never publishes, and `catalyst-nt`'s publisher discards what it reads, so
`nt.rs` subscribes to `Request` with `"all": true` and publishes the rest,
using `catalyst-nt`'s frame helpers. It sleeps in `poll()` on the socket and a
wake pipe, so a response goes out as soon as it is ready and the link costs
about ten wakeups a second otherwise.

## Build and test

```sh
cargo test -p arc-jobs                           # unit tests and tests/e2e.rs (an in-process NT4 server)
cargo build --profile arc-jobs -p arc-jobs       # the board build: release with panic = "unwind"
```

The workspace's release profile aborts on panic; the `arc-jobs` profile keeps
unwinding so a panicking job is answered (`job panicked: …`) and the service
carries on.
