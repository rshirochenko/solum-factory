# Multi-stage build for the Solum Weave Router (pure Rust — no Node/Python).
FROM rust:1.83-bookworm AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
COPY db ./db

RUN cargo build --release -p router-bin

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/router /usr/local/bin/router

ENV PORT=8080
EXPOSE 8080

HEALTHCHECK --interval=5s --timeout=3s --retries=12 \
  CMD curl -fsS "http://127.0.0.1:${PORT}/livez" || exit 1

ENTRYPOINT ["/usr/local/bin/router"]
