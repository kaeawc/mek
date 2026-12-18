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

# Debian slim, not distroless: the git mirrors run `git` itself (#51, the owner's choice in #184).
# Same Debian release as the build image, so /mek links against the same glibc.
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /mek /mek
EXPOSE 8080
ENV MEK_ADDR=0.0.0.0:8080
# Fly mounts the volume owned by root. The entrypoint, as root, gives the mirrors' directory to the
# unprivileged user distroless used (65532) and then runs mek as that user, never as root.
COPY ci/entrypoint.sh /entrypoint.sh
ENTRYPOINT ["/entrypoint.sh"]
