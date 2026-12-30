# Multi-stage image for the standalone DSA API server.
# Feature tier is selected at build time:
#   docker build --build-arg DSA_FEATURES=lite|standard|full -t dsa-server:standard .

# Base images are overridable for air-gapped / mirror-based builds.
ARG RUST_IMAGE=rust:1.97.1-slim-bookworm
ARG RUNTIME_IMAGE=debian:bookworm-slim

# ---- Build stage -----------------------------------------------------------
FROM ${RUST_IMAGE} AS builder

# rusqlite uses bundled SQLite (needs a C compiler); the `full` tier's Futu
# client generates protobuf bindings with prost-build (needs protoc).
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential \
        ca-certificates \
        pkg-config \
        protobuf-compiler \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build

COPY . .

ARG DSA_FEATURES=standard
ENV PROTOC=/usr/bin/protoc

RUN case "$DSA_FEATURES" in \
      lite) \
        cargo build --release --locked -p dsa-server --no-default-features --features lite ;; \
      standard) \
        cargo build --release --locked -p dsa-server ;; \
      full) \
        cargo build --release --locked -p dsa-server --features full ;; \
      *) \
        echo "unsupported DSA_FEATURES='$DSA_FEATURES' (expected lite|standard|full)" >&2 \
        && exit 1 ;; \
    esac

# ---- Runtime stage ---------------------------------------------------------
FROM ${RUNTIME_IMAGE} AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 dsa \
    && useradd --system --uid 10001 --gid dsa --home-dir /data --shell /usr/sbin/nologin dsa \
    && mkdir -p /data \
    && chown -R dsa:dsa /data

COPY --from=builder /build/target/release/dsa-server /usr/local/bin/dsa-server

ENV DSA_LISTEN_ADDR=0.0.0.0:8000 \
    DSA_DATABASE_PATH=/data/dsa.db \
    RUST_LOG=info

USER dsa
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8000

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8000/api/health || exit 1

ENTRYPOINT ["/usr/local/bin/dsa-server"]
