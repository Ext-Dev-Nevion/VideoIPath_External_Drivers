# Blackmagic Videohub 0.0.1

First public Rust driver release for Blackmagic Videohub SDI routers. VideoIPath
Panel can read and set crosspoints, port labels and output lock ownership.
Router-originated changes are pushed to VideoIPath. Compatible writes share
one device command while retaining per-value confirmation and failure reporting.
Native Matrix/Connect routing and markerless Ethernet preludes are outside this
release's scope.

- **Package:** Driver Hub schema v2, `linux/amd64`.
- **Validation:** The release image is tested with a TLS SPEC-23 peer and a
  synthetic Videohub. Development checks used a Smart Videohub 12G 40×40
  with Ethernet protocol 2.8 (firmware not reported). VideoIPath 2026.4.0 lab
  parameter reads and Panel display were checked on an unidentified development
  build. The release image has not been commissioned against physical hardware
  and VideoIPath together.
- **Upgrade and rollback:** There is no earlier public release. For an existing
  local build, save its image and deployment settings, stop it before starting
  this image, and keep the same node UUID. To revert, stop this release and
  restore the saved image and settings. Rolling back does not undo physical
  router changes.

## Source and notices

The driver is GPL-3.0-only. The deployment bundle includes `LICENSE`, the
released driver source under `sources/blackmagic-videohub.tar.gz`, and the
original Cargo dependency source and notices under `sources/crates/`.
`sources/` also includes the pinned Rust standard library source. See
`notices/` for upstream license texts. The image retains its Distroless/Debian
package copyrights and package versions; the corresponding sources are at the
[Distroless project](https://github.com/GoogleContainerTools/distroless) and the
[Debian source archive](https://snapshot.debian.org/package/). No vendor SDK or
device firmware is included. Keep the deployment bundle with the OCI archive
when redistributing the image.
