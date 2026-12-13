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

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /mek /mek
EXPOSE 8080
ENV MEK_ADDR=0.0.0.0:8080
ENTRYPOINT ["/mek", "serve"]
