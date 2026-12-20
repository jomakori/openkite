# syntax=docker/dockerfile:1

# Semver stamped into the server binary and the hydrated UI; override with
# --build-arg OPENKITE_VERSION=<semver>. Redefine (without a value) in each
# stage that compiles so no stage silently falls back to the Cargo placeholder.
ARG OPENKITE_VERSION=0.0.0-dev

# Hydration bundle: a wasm32 release build of openkite-web plus the
# wasm-bindgen glue, pinned to the version crates/openkite-web/Cargo.toml
# pins for its wasm32 dependency table. Lives in its own stage so the
# native build stage below never needs the wasm32 target or toolchain.
FROM rust:1.100-bookworm AS hydrate-assets
ARG OPENKITE_VERSION
ENV OPENKITE_VERSION=${OPENKITE_VERSION}
WORKDIR /src
COPY . .
RUN rustup target add wasm32-unknown-unknown \
    && cargo install wasm-bindgen-cli --version 0.2.130 --locked \
    && cargo build --release -p openkite-web --target wasm32-unknown-unknown --features hydrate \
    && mkdir -p /assets \
    && wasm-bindgen --target web --out-dir /assets --out-name openkite --no-typescript \
        target/wasm32-unknown-unknown/release/openkite_web.wasm

FROM rust:1.100-bookworm AS build
ARG OPENKITE_VERSION
ENV OPENKITE_VERSION=${OPENKITE_VERSION}
WORKDIR /src
COPY . .
# build.rs bakes the whole dist/ tree in via include_bytes! (see
# assets.rs's generated manifest), so the hydration bundle must exist
# before this build runs.
COPY --from=hydrate-assets /assets /src-assets
ENV OPENKITE_WEB_ASSETS=/src-assets
RUN cargo build --release -p openkite-web --features hydrate,fixtures

FROM debian:bookworm-slim
# Upgrade the base packages so the image scan starts from the current point release.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && apt-get -y upgrade \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/openkite-web /usr/local/bin/openkite-web
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/openkite-web"]
