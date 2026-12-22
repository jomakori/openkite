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
# Binaryen pinned for the wasm-opt -Oz pass over the hydration bundle.
ARG TARGETARCH
RUN set -eu; \
    case "${TARGETARCH}" in \
        amd64) binarch=x86_64; sha=1d36402f83ccef82f7d53ed5cc4a1f55b73b4e9e141e469397cdcdc33d46f6dd ;; \
        arm64) binarch=aarch64; sha=9dee1c7735f4aaff2a18bd62b6087147f49dff66e709de436ffa7560a208c4df ;; \
        *) echo "unsupported architecture: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o /tmp/binaryen.tar.gz "https://github.com/WebAssembly/binaryen/releases/download/version_134.a/binaryen-version_134.a-${binarch}-linux.tar.gz"; \
    echo "${sha}  /tmp/binaryen.tar.gz" | sha256sum -c -; \
    mkdir -p /opt/binaryen; \
    tar -xzf /tmp/binaryen.tar.gz -C /opt/binaryen --strip-components=1; \
    ln -s /opt/binaryen/bin/wasm-opt /usr/local/bin/wasm-opt; \
    rm /tmp/binaryen.tar.gz
RUN rustup target add wasm32-unknown-unknown \
    && cargo install wasm-bindgen-cli --version 0.2.130 --locked \
    && cargo build --release -p openkite-web --target wasm32-unknown-unknown --features hydrate \
    && mkdir -p /assets \
    && wasm-bindgen --target web --out-dir /assets --out-name openkite --no-typescript \
        target/wasm32-unknown-unknown/release/openkite_web.wasm \
    && wasm-opt -Oz --enable-bulk-memory-opt --enable-nontrapping-float-to-int /assets/openkite_bg.wasm -o /assets/openkite_bg.opt.wasm \
    && mv /assets/openkite_bg.opt.wasm /assets/openkite_bg.wasm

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
