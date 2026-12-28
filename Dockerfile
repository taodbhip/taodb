# ── Build stage ──
# Note: rustc ≥ 1.89 required by redb 4.1.0 + darling 0.23.0.
# Toolchain pin tracks Cargo.lock — bump when Cargo.toml dependencies move.
FROM rust:1.89-slim-bookworm AS builder

# Optional: build-time license signing secret for the Commercial Edition (Team/Enterprise).
# Empty/unset falls back to the source-build dev secret (demo only). Set this in production builds.
ARG TAODB_LICENSE_SECRET=

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src/ src/

RUN TAODB_LICENSE_SECRET="${TAODB_LICENSE_SECRET}" cargo build --release && \
    strip target/release/taodb

# ── Runtime stage ──
FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && \
    rm -rf /var/lib/apt/lists/*

COPY --from=builder /build/target/release/taodb /usr/local/bin/taodb

RUN useradd --system --create-home taodb && mkdir -p /data && chown taodb:taodb /data
USER taodb

VOLUME ["/data"]
EXPOSE 8765

ENTRYPOINT ["taodb"]
CMD ["serve", "--addr", "0.0.0.0:8765", "--data", "/data"]
