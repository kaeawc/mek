# syntax=docker/dockerfile:1.7
# Multi-stage build with BuildKit cache mounts: the cargo registry, git checkouts and target dir
# persist between builds, so a source-only change recompiles just the workspace crates.

FROM rust:1.100.1-slim-bookworm AS build
# `dist` (thin LTO, 1 CGU) is the smallest; `--build-arg PROFILE=release` builds faster.
# fly.toml sets both of these for the deployed image.
ARG PROFILE=dist
# OpenTelemetry, Postgres and Valkey. `--build-arg FEATURES=` for none.
ARG FEATURES=full
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --locked --profile "$PROFILE" -p mek --features "$FEATURES" && cp "target/$PROFILE/mek" /mek

# The app's web build (app/README.md, "Build"), served under /app/ by `mek serve --app-dir`. Its own
# stage, so BuildKit builds it beside the server. It takes Rune's `web-build.sh` and `rune` CLI from a
# checkout of the revision app/Cargo.toml pins, which must name the same one.
FROM rust:1.100.1-slim-bookworm AS web
ARG RUNE_REV=abf904d277189c0c11681fec3a14cd919b852e62
ARG WASM_BINDGEN=0.2.129
# Python 3.11 (bookworm's) for web-build.sh; git for the Rune checkout and the app's git dependencies.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git python3 \
    && rm -rf /var/lib/apt/lists/*
# The image's toolchain for every build, Rune's checkout included (its rust-toolchain.toml names another).
ENV RUSTUP_TOOLCHAIN=1.100.1
# Its own cargo caches: cargo locks them in CARGO_HOME, outside the mounts, so the `build` stage
# running beside this one must never share them.
RUN rustup target add wasm32-unknown-unknown
RUN --mount=type=cache,id=web-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=web-cargo-git,target=/usr/local/cargo/git \
    cargo install --locked --root /tools wasm-bindgen-cli --version "$WASM_BINDGEN"
WORKDIR /rune
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/anomalyco/rune "$RUNE_REV" \
    && git checkout -q FETCH_HEAD
RUN --mount=type=cache,id=web-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=web-cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,target=/rune/target \
    cargo build --locked --release -p rune-cli && cp target/release/rune /tools/bin/rune
WORKDIR /src
COPY . .
RUN grep -q "rev = \"$RUNE_REV\"" app/Cargo.toml || { echo "app/Cargo.toml pins another Rune revision than RUNE_REV" >&2; exit 1; }
RUN --mount=type=cache,id=web-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=web-cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/app/target \
    cd app && PATH="/tools/bin:$PATH" RUNE_CLI=/tools/bin/rune /rune/scripts/web-build.sh mek-app --split --dual-gpu --out /web

# Debian slim, not distroless: the git mirrors run `git` itself (#51, the owner's choice in #184).
# Same Debian release as the build image, so /mek links against the same glibc.
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /mek /mek
COPY --from=web /web /app
# The app under /app/ (crates/mek-server/src/app.rs), behind Cloudflare Access when it is configured.
ENV MEK_APP_DIR=/app
EXPOSE 8080
ENV MEK_ADDR=0.0.0.0:8080
# Fly mounts the volume owned by root. The entrypoint, as root, gives the mirrors' directory to the
# unprivileged user distroless used (65532) and then runs mek as that user, never as root.
COPY ci/entrypoint.sh /entrypoint.sh
ENTRYPOINT ["/entrypoint.sh"]
