# The version of rust-toolchain.toml, on the Debian release of the runner stage.
FROM rust:1.100.1-trixie AS builder

WORKDIR /usr/src/aether

# Only holds the snapshot, for the user of the runner stage.
RUN mkdir /data

COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=target \
    cargo build --release --locked --package aether \
 && cp target/release/aether /usr/local/bin/aether

FROM gcr.io/distroless/cc-debian13:nonroot AS runner

COPY --from=builder /usr/local/bin/aether /usr/local/bin/aether
COPY --from=builder --chown=65532:65532 /data /data

ENV SNAPSHOT_PATH=/data/snapshot

ENTRYPOINT ["aether"]
