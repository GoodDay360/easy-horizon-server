# Easy Horizon server in one command

From a clone of this repository (or with only the `horizon-server` script):

```sh
./horizon-server start
```

The first start asks whether you agree to the [Minecraft EULA](https://aka.ms/MinecraftEULA), sets everything
up, and runs the server with its console on your terminal. Ctrl-C stops it (it saves first). Later starts find
everything in place and run at once.

## What the first start does

On armv7 Linux (Raspberry Pi OS 32-bit and similar boards), with no Java:

1. Downloads `easy-horizon-server-linux-armv7.tar.gz` from this project's latest release and checks it against
   the release's `SHA256SUMS`. It holds `horizon-server`, `horizon-engine`, `horizon-wasm-std.wasm`,
   `horizon-prepare` and `easy-horizon-files`.
2. Downloads the release's facts archive, `horizon-facts-26.4.1.zip`, checked the same way. It holds the tables
   Horizon computes from Minecraft ([prepare-without-java.md](prepare-without-java.md)): no Mojang code, assets
   or jars.
3. `easy-horizon-files fetch` downloads Minecraft 26.4.1's client jar and asset index from Mojang, each checked
   against the SHA-1 that `research-lock.json` pins.
4. `horizon-prepare assemble` makes the game files from the facts archive and the client jar, in Rust.
5. `horizon-server import-resources` checks them and puts them in the server's `resources/` folder.
6. `horizon-server init` writes `server.toml`, and the server runs.

Steps 2 to 5 run only when the server has no game files yet, and again after `update` brings new programs (a
facts archive only fits the programs of its own release). The armv7 build needs glibc 2.35 or newer (Raspberry
Pi OS bookworm and newer).

On x86-64 Linux, Windows (in Git Bash) and macOS on Apple Silicon there is no server bundle yet, so the script
uses the Easy Horizon launcher instead: it installs the newest Horizon build, downloads Minecraft's files and
Mojang's Java, prepares them, and creates and runs the server.

Everything goes into one folder: `.local/easy-server` in a checkout, `horizon-server-data` beside the script
otherwise, or the folder `HORIZON_SERVER_HOME` names.

## Commands

| Command | What it does |
|---|---|
| `start` | Sets up what is missing, then runs the server in the foreground |
| `start --background` | The same, in the background |
| `setup` | Sets up without starting |
| `stop`, `status`, `logs`, `restart`, `backup` | Passed to `horizon-server` |
| `whitelist`, `op`, `deop`, `ban`, `pardon` | Passed to `horizon-server` |
| `cmd COMMAND...` | A console command for the running server, for example `cmd say hi` |
| `update` | Gets the newest programs and makes the game files again; stop the server first |

Options for the first start: `--name NAME`, `--player NAME` (repeatable; the first one is an operator),
`--offline`, `--open` (no whitelist), `--seed SEED`, `--accept-eula`. `--port N` works on any start.
`HORIZON_EULA=true` agrees to the EULA the same way `--accept-eula` does, for scripts.

## The wasm std member

`horizon-wasm-std.wasm` is the standard library that wasm mods link against when the game loads them. It sits
beside `horizon-engine` in the bundle, built by `cargo horizon-mod wasm-std` with the pinned toolchain in
`tools/ci/rust-version`. Without it the server runs, but wasm mods don't load.

## How the release builds them

- `tools/ci/easy_server_bundle.sh armv7` cross-builds the bundle on an Ubuntu 22.04 runner with Ubuntu's
  `gcc-arm-linux-gnueabihf`, then starts each program under `qemu-arm` as a check.
- `tools/ci/easy_facts.sh` builds the facts archive on an Ubuntu runner with JDK 25: it downloads the pinned
  Minecraft files into a temporary folder (never published), prepares them with the Java exporters, and packs the
  tables with `horizon-prepare pack-facts`.

One workflow, `easy-server.yml`, runs them, and what it runs depends on the push:

- A push to `main`, or a pull request: only `easy_server_bundle.sh armv7 --check`, a cross `cargo check` that
  catches code which only compiles on 64-bit. No release.
- A push to `build`: the draft release. The launcher, the server bundle and the facts archive are built and signed
  together. If the bundle or the facts archive fails, the launcher's release still goes out, without them.
- Started by hand: the bundle and the facts archive only, kept as run artifacts, with no release.

## Adding a platform

The game-files steps are the same on every platform; only the programs differ. To give another platform the
Rust-only route:

1. Add its entry to `tools/ci/easy_server_bundle.sh` (commented examples for x86-64 Linux and Windows are there).
2. Add it to the `server` and `check` matrices in `easy-server.yml`, with the runner it builds on.
3. Uncomment or add its line in the bundle table near the top of `./horizon-server`.

That platform then sets up like armv7, and the launcher route is no longer used for it.
