ARG DRIVER_VERSION=0.0.1
FROM rust:1.100.0-alpine@sha256:8d0e82abfdf9a38071e07cabc5afba4ddbe077631a80e4e742a760c38beadc33 AS builder
WORKDIR /build
COPY rust-toolchain.toml ./
RUN rustc -V
COPY Cargo.toml Cargo.lock VERSION ./
COPY src/ src/
ARG DRIVER_VERSION
RUN cargo build --release --locked \
    && test "$(target/release/blackmagic-videohub --version)" = "$DRIVER_VERSION" \
    && test "$(tr -d '\r\n' <VERSION)" = "$DRIVER_VERSION" \
    && install -d -m 0755 -o 65532 -g 65532 /runtime/locks
# Retain the notices accompanying the actual crate sources and linked Rust standard library.
RUN set -eu; dest=/runtime/usr/share/doc/blackmagic-videohub; mkdir -p "$dest"; \
    cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$dest/"; \
    for crate in "$CARGO_HOME"/registry/src/*/*; do \
      for file in "$crate"/[Ll][Ii][Cc][Ee][Nn][Ss]* "$crate"/[Nn][Oo][Tt][Ii][Cc][Ee]* "$crate"/[Cc][Oo][Pp][Yy][Ii][Nn][Gg]*; do \
        if [ -e "$file" ]; then mkdir -p "$dest/${crate##*/}"; cp -RL "$file" "$dest/${crate##*/}/"; fi; \
      done; \
    done

FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5
ARG DRIVER_VERSION
LABEL org.opencontainers.image.version="${DRIVER_VERSION}"
COPY --from=builder /build/target/release/blackmagic-videohub /usr/local/bin/blackmagic-videohub
COPY --from=builder /runtime/ /
COPY --chmod=0444 LICENSE /usr/share/doc/blackmagic-videohub/LICENSE
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/blackmagic-videohub"]
