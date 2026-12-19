# syntax=docker/dockerfile:1.7
# A mek machine: what `mek job` runs a job on (docs/machines.md). Built and pushed to Fly's registry
# by deploy.yml beside the server; FlyProvider starts it with MEK_URL and the job's token.

FROM rust:1.100.1-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --locked --profile release -p mek && cp target/release/mek /mek

# Ubuntu, as GitHub's runners and simee's: tenants' C dependencies build here as there. Pinned by digest,
# which pins packages.txt's versions too. Newer glibc than bookworm's, so /mek runs here.
FROM ubuntu:24.04@sha256:b70dd3c4c01054b2d52f59986b17a9b070612a0a8eee1bc8a8dde885bd120e18
ENV DEBIAN_FRONTEND=noninteractive
COPY ci/machine/packages.txt /tmp/packages.txt
RUN apt-get update \
    && grep -v '^#' /tmp/packages.txt | xargs apt-get install -y --no-install-recommends \
    && rm -rf /var/lib/apt/lists/* /tmp/packages.txt

# Toolchains in /opt/rustup, given to `job`: a machine runs one job and is destroyed, so the job may
# add the toolchain its repository pins (in the network phase) without asking root.
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
COPY ci/machine/toolchains.txt /tmp/toolchains.txt
RUN useradd --create-home --uid 1001 --shell /bin/sh job \
    && grep -v '^#' /tmp/toolchains.txt \
       | xargs -I{} rustup toolchain install {} --no-self-update --profile minimal --component clippy,rustfmt \
    && chown -R job:job /opt/rustup && rm /tmp/toolchains.txt

# cargo-nextest, as ci/tools.txt pins it, checked against ci/tools.sha256.
ARG NEXTEST=0.9.152
COPY ci/tools.sha256 /tmp/tools.sha256
RUN mkdir -p /opt/cargo/bin && cd /tmp \
    && curl -fsSL -o nextest.tar.gz "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-${NEXTEST}/cargo-nextest-${NEXTEST}-x86_64-unknown-linux-gnu.tar.gz" \
    && grep " cargo-nextest-${NEXTEST}-x86_64-unknown-linux-gnu.tar.gz\$" tools.sha256 | sed 's/ .*//' | xargs -I{} sh -c 'echo "{}  nextest.tar.gz" | sha256sum -c -' \
    && tar xzf nextest.tar.gz -C /opt/cargo/bin && rm nextest.tar.gz tools.sha256

COPY --from=build /mek /usr/local/bin/mek
RUN mkdir /work
WORKDIR /work
# Root, so `mek job` can hand the source to `job` and cut the command off from the network.
ENTRYPOINT ["/usr/local/bin/mek", "job", "--dir", "/work"]
