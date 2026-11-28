# syntax=docker/dockerfile:1
#
# GOR headless container. Linux, no window, no MuJoCo, no network needed at run time.
#
#   docker build -f docker/Dockerfile -t gor-headless .
#   docker run --rm --network none gor-headless                  # default: smoke
#   docker run --rm --network none gor-headless pack verify
#
# Optional second target (MuJoCo-backed gor-physics tests on Linux):
#   docker build -f docker/Dockerfile --target physics-tests -t gor-physics-tests .
#   docker run --rm gor-physics-tests
#
# The default (last) stage is `runtime`, so a plain `docker build` produces the small image.

ARG RUST_VERSION=1.99.1

# ---------------------------------------------------------------- stage 1: build gor-headless
FROM rust:${RUST_VERSION}-slim-bookworm AS build
ARG RUST_VERSION
# rust-toolchain.toml pins the same version; this stops rustup from fetching its extra components.
ENV RUSTUP_TOOLCHAIN=${RUST_VERSION} \
    CARGO_TERM_COLOR=never
WORKDIR /src
# Cargo needs every workspace member's manifest to resolve the workspace, so the whole crates/ tree is copied.
COPY rust-toolchain.toml Cargo.toml Cargo.lock ./
COPY .cargo .cargo
COPY crates crates
RUN cargo build --release --locked -p gor-cli \
 && strip target/release/gor-headless

# ---------------------------------------------------------------- optional: MuJoCo physics tests on Linux
FROM rust:${RUST_VERSION}-bookworm AS physics-tests
ARG RUST_VERSION
ARG MUJOCO_VERSION=3.17.0
# SHA-256 of mujoco-3.17.0-linux-x86_64.tar.gz as first observed on 2026-11-28 (trust on first use;
# scripts/setup.ps1 pins only the Windows archive). A changed upstream archive fails the build.
ARG MUJOCO_SHA256=b3246fc698ca27e05ce36047fe2b6866fe23c9e95a26b3a84dd48f011b85e3e4
ENV RUSTUP_TOOLCHAIN=${RUST_VERSION} \
    CARGO_TERM_COLOR=never \
    MUJOCO_DYNAMIC_LINK_DIR=/opt/mujoco-${MUJOCO_VERSION}/lib \
    LD_LIBRARY_PATH=/opt/mujoco-${MUJOCO_VERSION}/lib
RUN curl -fsSL -o /tmp/mj.tgz "https://github.com/google-deepmind/mujoco/releases/download/${MUJOCO_VERSION}/mujoco-${MUJOCO_VERSION}-linux-x86_64.tar.gz" \
 && echo "${MUJOCO_SHA256}  /tmp/mj.tgz" | sha256sum -c - \
 && mkdir -p /opt && tar -xzf /tmp/mj.tgz -C /opt && rm /tmp/mj.tgz
WORKDIR /src
COPY rust-toolchain.toml Cargo.toml Cargo.lock ./
COPY .cargo .cargo
COPY crates crates
COPY assets assets
COPY fixtures fixtures
RUN cargo test --locked -p gor-physics --no-run
CMD ["cargo", "test", "--locked", "-p", "gor-physics"]

# ---------------------------------------------------------------- stage 2: small runtime image
FROM debian:bookworm-slim AS runtime
RUN useradd --system --create-home --uid 10001 --shell /usr/sbin/nologin gor
# Layout mirrors the Windows package: assets/ and fixtures/ beside bin/.
COPY --from=build /src/target/release/gor-headless /opt/gor/bin/gor-headless
COPY assets /opt/gor/assets
COPY fixtures/golden /opt/gor/fixtures/golden
ENV PATH=/opt/gor/bin:${PATH} \
    GOR_ASSETS=/opt/gor/assets \
    GOR_HOME=/home/gor/data
RUN mkdir -p /home/gor/data && chown -R gor /home/gor
USER gor
WORKDIR /home/gor
ENTRYPOINT ["gor-headless"]
CMD ["smoke"]
