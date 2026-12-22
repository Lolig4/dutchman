# syntax=docker/dockerfile:1
#
# The `dutchman` command, the `dutchman-mcp` server and the `dutchman-web` browser interface,
# without the desktop app. docs/docker.md says how to build and run it.

# The same Rust as the workspace's rust-version (Cargo.toml); update both together.
FROM rust:1.89-bookworm AS build
# How many crates to compile at once (default: one per core). Each can take more than 1 GB, so
# lower it where the build runs short of memory, for example --build-arg CARGO_BUILD_JOBS=2. Cargo
# reads the variable itself; it must not be empty, so the default is `default`.
ARG CARGO_BUILD_JOBS=default
WORKDIR /src
COPY . .
# Bound both network stalls and the entire build, including dependency fetches.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    CARGO_HTTP_TIMEOUT=60 CARGO_NET_RETRY=3 \
    timeout --kill-after=30s 150m cargo build --release --locked -p dutchman -p dutchman-web --bins \
 && install -m 0755 target/release/dutchman target/release/dutchman-mcp target/release/dutchman-web /usr/local/bin/

FROM debian:bookworm-slim
ARG TARGETARCH
# Optional: a SolidCraft release whose `solidcraft-cli` checks each written history
# (Linux x86_64 or ARM64). Give both, for example --build-arg SOLIDCRAFT_VERSION=0.42.0
# --build-arg SOLIDCRAFT_SHA256=<the SHA-256 of the release archive for this architecture>.
ARG SOLIDCRAFT_VERSION=
ARG SOLIDCRAFT_SHA256=

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*

RUN --mount=type=bind,from=build,source=/usr/local/bin,target=/mnt/bin set -eu; \
    install -m 0755 /mnt/bin/dutchman /mnt/bin/dutchman-mcp /mnt/bin/dutchman-web /usr/local/bin/; \
    if [ -n "$SOLIDCRAFT_VERSION" ]; then \
      case "$TARGETARCH" in amd64) arch=x86_64 ;; arm64) arch=aarch64 ;; \
        *) echo "SolidCraft releases are for Linux x86_64 and ARM64" >&2; exit 1 ;; esac; \
      if [ -z "$SOLIDCRAFT_SHA256" ]; then echo "SOLIDCRAFT_SHA256 is needed with SOLIDCRAFT_VERSION" >&2; exit 1; fi; \
      apt-get update; apt-get install -y --no-install-recommends curl; \
      archive="solidcraft-${SOLIDCRAFT_VERSION}-linux-${arch}.tar.gz"; \
      curl -fsSL --connect-timeout 15 --max-time 300 --retry 3 --retry-max-time 600 -o "/tmp/$archive" "https://github.com/tangency-labs/solidcraft/releases/download/v${SOLIDCRAFT_VERSION}/$archive"; \
      echo "${SOLIDCRAFT_SHA256}  /tmp/$archive" | sha256sum -c -; \
      mkdir -p /opt/solidcraft; tar -xzf "/tmp/$archive" -C /opt/solidcraft --strip-components=1; \
      ln -s /opt/solidcraft/bin/solidcraft-cli /usr/local/bin/solidcraft-cli; \
      apt-get purge -y curl; apt-get autoremove -y; rm -rf /var/lib/apt/lists/* "/tmp/$archive"; \
    fi; \
    dutchman --version

RUN useradd --create-home --uid 1000 dutchman
USER dutchman
WORKDIR /work
# For `dutchman-web` (docs/web.md): listen on every network, on port 8080.
ENV DUTCHMAN_WEB_LISTEN=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["dutchman"]
CMD ["--help"]
