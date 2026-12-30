#!/usr/bin/env bash
# easy-horizon: the server bundle for one platform, in dist/easy-horizon-server-<platform>.tar.gz (.zip on
# Windows). ./horizon-server downloads it on that machine. It holds:
#   horizon-server
#   horizon-engine          the server build of the game (no audio, no controllers)
#   horizon-wasm-std.wasm   the std member wasm mods link against, beside the engine
#   horizon-prepare         its `assemble` makes the game files from the release's facts archive, no Java
#   easy-horizon-files      downloads the pinned client jar and asset index from Mojang for it
#
#   tools/ci/easy_server_bundle.sh armv7           # the bundle
#   tools/ci/easy_server_bundle.sh armv7 --check   # only `cargo check` for the target (32-bit errors)
#
# No game files are in it: the server makes them on its first start (tools/ci/easy_facts.sh, docs/easy-server.md).
#
# A platform is one entry below. A cross target (built on an Ubuntu x86-64 runner) names Ubuntu's cross gcc prefix
# and the qemu that runs its programs for the check at the end; a native one (built on a runner of its own: the
# `os` of its matrix entry in easy-server.yml) names neither. Adding one: an entry here, an entry in the `server`
# and `check` matrices of easy-server.yml, and its line in ./horizon-server's bundle table.
set -euo pipefail
cd "$(dirname "$0")/../.."

name=${1:?usage: easy_server_bundle.sh PLATFORM [--check]}
check=0
[ "${2:-}" = --check ] && check=1
gnu=""
qemu=""
case "$name" in
    armv7)
        platform=linux-armv7
        target=armv7-unknown-linux-gnueabihf
        gnu=arm-linux-gnueabihf
        qemu=qemu-arm
        ;;
    # Native, on ubuntu-22.04:
    # x64)
    #     platform=linux-x86_64
    #     target=x86_64-unknown-linux-gnu
    #     ;;
    # Native, on windows-latest:
    # windows-x64)
    #     platform=windows-x64
    #     target=x86_64-pc-windows-msvc
    #     ;;
    *) echo "no server bundle for $name yet" >&2; exit 1 ;;
esac
exe=""
[[ "$target" == *windows* ]] && exe=.exe
toolchain=$(cat tools/ci/rust-version)

if [ -n "$gnu" ]; then
    sudo apt-get update -q
    sudo apt-get install -y -q "gcc-$gnu" "g++-$gnu" "binutils-$gnu" qemu-user
    env_target=${target//-/_}
    upper=${env_target^^}
    # The cross compiler for C parts (mimalloc, zstd and the like) and the final link.
    export "CC_$env_target=$gnu-gcc" "CXX_$env_target=$gnu-g++" "AR_$env_target=$gnu-ar"
    export "CARGO_TARGET_${upper}_LINKER=$gnu-gcc"
    export QEMU_LD_PREFIX=/usr/$gnu
fi
rustup toolchain install "$toolchain" --profile minimal \
    --target "$target" --target wasm32-unknown-unknown --component rust-src
export RUSTUP_TOOLCHAIN=$toolchain
# Replaces .cargo/config.toml's -Zthreads=8 (its threads cost memory) as upstream's release builds do.
export RUSTFLAGS=${RUSTFLAGS:-}

# Every --bin is named: one --bin limits the build to the binaries named, in all the packages listed.
tools=(-p horizon-server --bin horizon-server -p horizon-prepare --bin horizon-prepare -p easy-horizon-files --bin easy-horizon-files)
engine=(-p horizon-game --no-default-features --bin horizon-client)
if [ "$check" = 1 ]; then
    cargo check --locked --target "$target" "${tools[@]}"
    cargo check --locked --target "$target" "${engine[@]}"
    exit 0
fi
cargo build --release --locked --target "$target" "${tools[@]}"
cargo build --release --locked --target "$target" "${engine[@]}"

bin=target/$target/release
out=dist/easy-horizon-server-$platform
rm -rf "$out" && mkdir -p "$out"
for p in horizon-server horizon-prepare easy-horizon-files; do
    cp "$bin/$p$exe" "$out/"
done
cp "$bin/horizon-client$exe" "$out/horizon-engine$exe"
# The std member is wasm, the same for every platform: built for the host with the pinned toolchain.
cargo run --release --locked -p cargo-horizon-mod -- wasm-std "$PWD/$out/horizon-wasm-std.wasm"
test -s "$out/horizon-wasm-std.wasm"

# They start on the platform (under qemu for a cross target): --version and --help must not touch player data.
HORIZON_HOME=$(mktemp -d)
HORIZON_LAUNCHER_HOME=$(mktemp -d)
XDG_DATA_HOME=$(mktemp -d)
XDG_CONFIG_HOME=$(mktemp -d)
export HORIZON_HOME HORIZON_LAUNCHER_HOME XDG_DATA_HOME XDG_CONFIG_HOME HORIZON_NO_AUDIO=1
# qemu-user sizes the guest's main stack from RLIMIT_STACK (or QEMU_STACK_SIZE), not from what the
# guest asks for: the engine needs a 136 MiB main stack (horizon-guest-stack), past a runner's 16 MiB.
run() {
    if [ -n "$qemu" ]; then
        (ulimit -s 262144 2>/dev/null || true; QEMU_STACK_SIZE=256M "$qemu" "$@")
    else
        "$@"
    fi
}
for p in horizon-server horizon-prepare easy-horizon-files; do
    run "$out/$p$exe" --version
done
run "$out/horizon-engine$exe" --help > "$HORIZON_HOME/engine-help"
grep -q -- '--resources' "$HORIZON_HOME/engine-help"

files=("horizon-server$exe" "horizon-engine$exe" horizon-wasm-std.wasm "horizon-prepare$exe" "easy-horizon-files$exe")
if [ -n "$exe" ]; then
    (cd "$out" && 7z a "../easy-horizon-server-$platform.zip" "${files[@]}")
    ls -l "$out" "$out.zip"
else
    tar -C "$out" -czf "$out.tar.gz" "${files[@]}"
    ls -l "$out" "$out.tar.gz"
fi
