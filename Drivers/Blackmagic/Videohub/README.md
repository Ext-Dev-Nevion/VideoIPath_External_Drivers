# Blackmagic Videohub — VideoIPath Panel driver

One instance controls one physical Videohub over Ethernet using device-level
SPEC-23 Panel parameters. Driver ID: `blackmagic-videohub`. Version **0.0.1**
is a standalone Rust executable. Setting a source, label or lock parameter
changes the physical device.
In VideoIPath the **SDI Router** module reports one receiver per physical SDI
input and one sender per physical SDI output, using the dimensions and labels
reported by the router. Unlabelled connectors have numbered names. These
inventory ports do not advertise IP transport or native Matrix/Connect routing.

| Panel parameter (`N` is the chassis port number) | Access | Meaning |
| --- | --- | --- |
| `output-N-source` | Read/write when lock status is available | Input actually feeding this output, numbered from 1. Set the number to take that input on this output. |
| `output-N-source-label` | Read | Current input's name, or `Input N` using the **input** number when unlabelled. Updates on a route change or source rename. |
| `output-N-lock-state` | Read | `Unlocked`, `Locked from this control IP`, or `Locked from another IP`. Ownership follows the router's report, not the Hub UUID. |
| `output-N-lock-owned` | Read/write | `true` acquires the output lock; `false` releases an owned lock. The driver refuses takes and lock operations against another IP's lock; it never force-unlocks. |
| `input-N-label`, `output-N-label` | Read/write | Single-line UTF-8 port name, including spaces. Updating a label changes it on the router. |
| `device-model`, `device-friendly-name`, `device-unique-id` | Read | Hardware identity reported by the router. The hardware ID is separate from the stable Driver Hub node UUID. |
| `protocol-version`, `take-mode` | Read | Ethernet protocol version (not firmware) and the device's reported global Take Mode. The latter is status, not a staged Ethernet Take command. |

The router's initial dump supplies the model, dimensions and current routes.
The driver requires `END PRELUDE:` and a valid route for every output before
connecting to VideoIPath. Optional fields and controls are advertised only when
reported. A front-panel or third-party change updates the same Panel values.
Renaming an existing port updates its Panel value and any dependent selected-source
names on the same connection. Inventory connector names and static parameter titles
reflect the latest labels the next time VideoIPath requests the structure. Only a
change to the available controls (such as a newly reported lock capability) triggers
a catalog reconnect. Port IDs and existing Panel bindings remain stable.

All commands, including pings and status queries, share one serialized device
session. Adjacent writes to the same status table are sent in blocks of up to
32 rows. Ordering across tables is preserved, and already-satisfied values need
no write. The driver requires an ACK and fresh matching feedback for every
changed row. If feedback is missing after 25 ms or differs, it queries the table
once and compares against a complete post-ACK dump. A multi-value request reports
failures by parameter and is not atomic. A rejected query means the acknowledged
write is unconfirmed. The driver never replays an unconfirmed Take.
Older markerless devices are outside this milestone.

Short bursts of Panel writes execute in arrival order, with room for four requests
waiting behind the active write. The seven-second write budget starts at receipt;
overflow and expired queued requests fail without sending a hardware command.
Reads use the synchronized in-memory snapshot. Reads, keepalives, and unrelated
hardware feedback continue while a write awaits confirmation. A single WebSocket
writer sends ordered replies and notifications from a bounded queue. If the site
stops reading and the queue fills or a send times out, the session reconnects.
Unexpected reconnects use jittered backoff, capped at 30 seconds; peer closes
during repeated short-lived sessions can delay a site retry by up to 60 seconds
to reduce contention with a replacement allocation. Driver Hub owns singleton
scheduling.

## Driver Hub deployment

Use a Driver Hub version that accepts schema v2. For a ZIP build, upload the
contents of this directory with `Dockerfile`, `driver-config.json` and `VERSION`
at the archive root. For a Git build, select `Drivers/Blackmagic/Videohub` as
the build context. `VERSION` identifies the driver software, independently of
Hub's unique build ID. VideoIPath reports this version via `get_structure`, and
the image carries it in `org.opencontainers.image.version`. When changing
`VERSION`, update the Cargo package version and the matching Dockerfile argument;
the build verifies all three.

Select a VideoIPath site and configure
one instance per router. Allow outbound TCP to the router and verified TLS to
VideoIPath. The [declaration](driver-config.json) defines these inputs:

| Input | Source or default |
| --- | --- |
| `deviceHost` / `devicePort` | Management IP or hostname; TCP port defaults to `9990`. |
| `nodeId` | Stable device UUID supplied by Hub. Keep it across upgrades or host moves; use a different UUID for a second router. |
| `videoipathUrl` / `videoipathToken` | Site registration URL `wss://<host>/x-driver/v1` and site-managed bearer credential. The driver appends its own node ID. |
| `caBundle` | Optional allocation-local path to the site's public CA PEM. Omit for system trust. |
| `logLevel` | `debug`, `info` (default), `warning`, or `error`. Set `DRIVER_LOG_LEVEL` in manual Compose. |

After deployment, approve/add the discovered external driver in Inventory,
verify **Device UP**, then select a device parameter in a Panel parameter widget
(requires `VIP-OPTION-PARAMETER`). To display confirmed takes, bind the monitor
to `output-1-source` or `output-1-source-label`. The static `input-1-label`
parameter follows input renames only.

### Driver Hub health

| Probe | Behavior |
| --- | --- |
| `GET :8080/device` | `200` after a complete router snapshot. Every 10 s a heartbeat waits for the command channel, then has 2 s for its ACK. Connection failure, EOF or ACK timeout gives `503` with disconnected state; before the first result it returns an empty `503`. |
| `GET :8080/control` | `200` only with device contact **and** an authenticated VideoIPath WebSocket. Backend loss alone leaves device health independent. |

Both probes read in-memory status. Device loss tears down the backend session;
reconnection starts from a new router snapshot. No state volume is required by
Hub. No driver-side hardware actions are replayed on replacement.

### Reading the logs

In Driver Hub, open the deployment's active Nomad allocation and select **stderr**.
For an apparent restart, also check the previous allocation's stderr and Nomad
task events/restart count. For Compose, use `docker compose logs -f videohub`.
Each application record is a JSON line with a UTC `time`, `level` and `event`.
Runtime records include `driver_version`, `node_id` and `pid`. Session IDs and
the SPEC-23 `request_id` correlate an operation across requests, writes and
confirmation. Logs use a bounded queue off the driver's event loop. If the log
consumer stalls, records can be dropped; the next available record reports
`dropped_log_records`. Nomad manages allocation logs, and the example Compose
service rotates its container logs.

| Minimum level | What to look for |
| --- | --- |
| `error` | Startup failures report the affected setting or operation without including credentials, header values or frame contents. |
| `warning` | Lost/refused connections, busy or invalid writes, NAKs, deadlines and unconfirmed outcomes. During a continuous connection failure the first and every 30th retry are reported here; all attempts are visible at `debug`. |
| `info` | Startup/shutdown, synchronized router and authenticated backend sessions, advertised structure, write batch size and request/result timing, intentional catalog refreshes. |
| `debug` | Individual write outcomes (including already-satisfied values), SPEC-23 request types/IDs, Videohub commands and ACK timing, status blocks, explicit readbacks and asynchronous notifications. No raw wire dumps, label text, bearer headers or remote error payloads. |

**Two quick label edits:** look for each request's `panel.write_requested` and
`panel.set_response` on the same `backend_session`. `panel.set_busy` means the
write queue was full. `videoipath.catalog_refresh` is reserved for a change in
available controls; the driver then reconnects without the failure-retry delay.
A fresh `videoipath.connected` with the same `device_session` indicates the router
session survived. A fresh
`driver.started` indicates a new process. Enable `debug` in the instance's
configuration and apply/restart to trace a reproduction; the default `info`
level normally suffices to distinguish refresh from failure.

## Offline installation from a release

Verify the release assets as described in the repository's [publishing guide](https://github.com/VideoIPath/VideoIPath_External_Drivers/blob/main/Drivers/RELEASING.md#discovery-import-and-recovery).
Driver Hub imports the verified release directly. For manual Compose, load the
verified OCI image into the local Docker engine, unpack `deployment.tar.gz`,
and copy `.env.example` to `.env`. Set `DRIVER_IMAGE` to the verified local image
reference and fill in the connection inputs below. Run
`docker compose up -d --no-build --pull never` from the extracted directory.
Keep the deployment bundle with the image when transferring it; see
`RELEASE-NOTES.md` for source and license information.

## Manual build and run from source

From this directory:

```sh
docker build -t local/blackmagic-videohub:0.0.1 .
cp .env.example .env
# Fill the local .env with the declared connection inputs and stable UUID.
docker compose up -d --no-build --pull never
docker compose ps
docker compose logs videohub
docker compose down
```

For a private CA with Compose, bind-mount the public bundle read-only and set
`VIDEOIPATH_CA_BUNDLE` to its absolute path **inside** the container. Use separate
Compose project names and environment files for different physical devices.
Manual Compose instances share a same-host UUID lock volume; Driver Hub owns
singleton scheduling in Nomad. Do not run both supervisors for the same device.

For a **local source ZIP**, extract it into an empty directory and build from
the directory containing `Dockerfile`. Driver Hub can also build that ZIP
directly. The build downloads the pinned toolchain, base images, and locked
crates; the resulting runtime image requires no dependency downloads.
Restrict access to `.env`. For an upgrade, keep the previous image, its
Compose file and settings. Stop the old instance, retain its node UUID, and
use the new Compose file with `DRIVER_IMAGE` set to the locally built tag.
For rollback, stop the replacement and restore the previous image and
deployment settings. A rollback does not undo physical routing changes.

## Native build and verification

Use rustup and the checked-in `rust-toolchain.toml`. From this directory:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
# With the same variables as Compose exported in the process environment:
./target/release/blackmagic-videohub
```

For the loopback TLS and TCP integration tests, use an available port 8080,
Python with `websockets==17.4`, and the `openssl` CLI (tested on Linux).
Run `python -m unittest discover -s tests -v` after the release build. Set
`VIDEOHUB_TEST_BINARY` to test a binary extracted from an image instead.
Python and OpenSSL are not dependencies of the driver executable.

The Tokio runtime uses one event loop per router. `wire.rs` frames the TCP
stream, `model.rs` owns the observed state, and `panel.rs` maps those observations
to stable SPEC-23 values. `device.rs` serializes only hardware commands;
`session.rs` services reads and keepalives while writes await feedback and
publishes deltas after the corresponding write response. Both connections use
`TCP_NODELAY`. Rustls verifies the peer certificate and hostname.

| Verification | Evidence |
| --- | --- |
| Smart Videohub 12G 40×40, Ethernet protocol 2.8 | Hardware checks were performed on **0.2.0-rust**. All 245 values were compared with an independent hardware connection. Takes, locks, label writes and external updates were exercised and the original settings verified across four fresh sessions. One whole-router snapshot differed for an unknown reason. Firmware was not reported. |
| TLS SPEC-23 peer and synthetic TCP router | Covers handshake, keepalive bursts, grouping and cross-table order, FIFO writes and overflow, partial errors, ACK/NAK, full-dump readback, cancellation, catalog refresh, health and reconnect. |
| VideoIPath / Driver Hub | The v2 declaration is checked by the repository validator. A live 2026.4.0 lab verified Videohub Inventory, parameter reads and Panel display on an unidentified development build. The 0.0.1 image has not been commissioned live, and browser-visible take latency was not measured. |

The driver is GPL-3.0-only (`LICENSE`); `Cargo.lock` identifies exact crate
versions. The image carries third-party notices in
`/usr/share/doc/blackmagic-videohub/`.
