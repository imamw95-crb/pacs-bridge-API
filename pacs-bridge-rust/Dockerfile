# Bridge SIMRS <-> Orthanc PACS — image produksi (Laravel for Rust)
#
# Build di server (butuh internet untuk crates.io):
#   docker build -f pacs-bridge-rust/Dockerfile -t pacs-bridge-rust:1 pacs-bridge-rust
#
# Container memakai port 8080 di dalam (di-map ke 127.0.0.1:8090 oleh deploy-rust.sh),
# data runtime tetap di /opt/pacs-bridge/data (volume), dan .env di-mount dari host
# supaya APP_KEY tidak ikut ke dalam image.

FROM rust:1.100-bookworm AS builder

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl fonts-dejavu-core \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /build/target/release/pacs-bridge-rust /app/pacs-bridge-rust
COPY public ./public
COPY setting.txt ./setting.txt

# Port internal 8080 (tidak perlu root), data di /app/data (di-mount dari host).
ENV SERVER_HOST=0.0.0.0 \
    SERVER_PORT=8080 \
    PACS_BASE_DIR=/app \
    TRUSTED_HOSTS=10.4.0.10,localhost,127.0.0.1

EXPOSE 8080
USER 33:33
CMD ["/app/pacs-bridge-rust"]
