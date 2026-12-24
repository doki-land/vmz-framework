#!/usr/bin/env bash
# Build the Linux GNU native addon inside the pinned manylinux_2_28 image.
#
# The image provides the glibc 2.28 sysroot, linker and startup objects, so every
# symbol version in the produced `.node` is bounded by GLIBC_2.28 regardless of
# the runner's host glibc. Rust is installed into the mounted CARGO_HOME cache;
# the exact toolchain comes from the repository's `rust-toolchain.toml`.
#
# Invoked from `publish-npm.yml` / `ci.yml` through `docker run`, never on the host.

set -euo pipefail

export CARGO_HOME="${CARGO_HOME:-/cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$CARGO_HOME/rustup}"
export RUSTUP_AUTO_INSTALL=1
export PATH="$CARGO_HOME/bin:$PATH"

if ! command -v rustup >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --no-modify-path --profile minimal --default-toolchain none
fi

# The rustup shim reads the pinned channel from rust-toolchain.toml on first use.
cargo --version
cargo build --manifest-path Cargo.toml --locked --release -p vmz-napi

# Record which glibc the link actually targeted; the ABI gate re-checks the output.
# Consume the whole stream so `pipefail` cannot observe SIGPIPE from an early-closing reader.
ldd --version | sed -n '1p'
