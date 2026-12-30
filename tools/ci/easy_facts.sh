#!/usr/bin/env bash
# easy-horizon: the facts archive (docs/prepare-without-java.md) for this commit, on an Ubuntu x86-64 runner with
# JDK 25 (JAVA_HOME): dist/horizon-facts-<version>.zip. It holds the tables Horizon computes from Minecraft (no
# Mojang code, assets or jars), so a server can make its game files with `horizon-prepare assemble`, in Rust, from
# its own download of the client jar. Its horizon-prepare must be built from the same commit as the archive.
#
#   JAVA_HOME=... tools/ci/easy_facts.sh
set -euo pipefail
cd "$(dirname "$0")/../.."

: "${JAVA_HOME:?JDK 25 is needed (actions/setup-java)}"
toolchain=$(cat tools/ci/rust-version)
version=$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' research-lock.json | head -1)
rustup toolchain install "$toolchain" --profile minimal
export RUSTUP_TOOLCHAIN=$toolchain RUSTFLAGS=${RUSTFLAGS:-}

cargo build --release --locked -p horizon-prepare --bin horizon-prepare -p easy-horizon-files --bin easy-horizon-files
bin=target/release

# Mojang's pinned files, outside the checkout, removed when this ends; nothing of them is published.
mc=$(mktemp -d "${RUNNER_TEMP:-/tmp}/easy-mc.XXXXXX")
trap 'rm -rf "$mc"' EXIT
"$bin/easy-horizon-files" fetch --out "$mc" --libraries --server

"$bin/horizon-prepare" --prepare --root . --minecraft-dir "$mc" --server-jar "$mc/server.jar" --java-home "$JAVA_HOME"
mkdir -p dist
"$bin/horizon-prepare" pack-facts --resources ".local/horizon-client/$version" --out "dist/horizon-facts-$version.zip"
ls -l "dist/horizon-facts-$version.zip"
