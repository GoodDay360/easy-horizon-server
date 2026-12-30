# Easy Horizon Server

A [Horizon](https://gitlab.com/horizon-rust/horizon) server (Minecraft: Java Edition 26.4.1, rewritten in Rust)
in one command. Vanilla 26.4.1 clients and Horizon clients can join it.

```sh
git clone https://github.com/GoodDay360/easy-horizon-server
cd easy-horizon-server
./horizon-server start
```

The first start asks whether you agree to the [Minecraft EULA](https://aka.ms/MinecraftEULA), downloads what
the server needs, sets it up and runs it, with its console in your terminal. Ctrl-C stops it and saves the world.
Later starts skip the setup and run at once.

This is an unofficial fork of Horizon. It isn't made by or affiliated with the Horizon team, Mojang or Microsoft.

## Where it runs

| Machine | How it sets up |
|---|---|
| armv7 Linux (Raspberry Pi OS 32-bit and similar boards) | This repository's armv7 server build, in Rust only: no Java |
| x86-64 Linux, Windows, macOS | Not supported yet: the script says so and stops |

The armv7 build needs glibc 2.35 or newer (Raspberry Pi OS bookworm and newer), plus `curl`, `tar` and
`sha256sum`.

## What the first start does on armv7

1. Downloads `easy-horizon-server-linux-armv7.tar.gz` from this repository's latest release and checks it
   against the release's `SHA256SUMS`. It holds `horizon-server`, `horizon-engine` (the game, built without audio
   or controllers), `horizon-wasm-std.wasm` (for wasm mods), `horizon-prepare` and `easy-horizon-files`.
2. Downloads the release's facts archive, `horizon-facts-26.4.1.zip`, checked the same way. It holds tables
   computed from Minecraft (block states, collision shapes, models, world generation data), not Mojang's code,
   assets or jars.
3. Downloads Minecraft 26.4.1's client jar and asset index from Mojang, each checked against the SHA-1 that
   `research-lock.json` pins.
4. Makes the game files from them with `horizon-prepare assemble`.
5. Checks the files and puts them in place with `horizon-server import-resources`.
6. Writes `server.toml` and starts the server.

Steps 2 to 5 run only when the server has no game files yet, and again after `update`.

## Commands

| Command | What it does |
|---|---|
| `./horizon-server start` | Sets up what is missing, then runs the server with its console |
| `./horizon-server start --background` | The same, in the background |
| `./horizon-server setup` | Sets up without starting |
| `./horizon-server stop`, `status`, `logs`, `restart`, `backup` | The server's own commands |
| `./horizon-server whitelist`, `op`, `deop`, `ban`, `pardon` | Manage players |
| `./horizon-server cmd say hi` | A console command for the running server |
| `./horizon-server update` | Newer programs and game files (stop the server first) |

Options for the first start:

| Option | Meaning |
|---|---|
| `--name NAME` | The server's name (default: My server) |
| `--player NAME` | Who may join; repeat it for more players. The first one is an operator |
| `--offline` | Don't check Minecraft accounts: anyone can join under any name |
| `--open` | No whitelist |
| `--seed SEED` | The new world's seed |
| `--port N` | The port (default 25565); works on any start |
| `--accept-eula` | Agree to the Minecraft EULA without being asked (or set `HORIZON_EULA=true`) |

An offline server (`--offline`) lets anyone in under any name: keep it on your own network or a tailnet, or share
the address only with people you trust.

Everything the server keeps goes into `.local/easy-server` in the clone: the programs, the world, the settings and
the game files. Set `HORIZON_SERVER_HOME` to use another folder.

## Parallel mob ticking (Async)

The [Async](https://github.com/AxalotLDev/Async) mod's parallel entity ticking is built into the server, with its
`/async` commands. It is off by default. To turn it on, add this to `server.toml`, or run `/async config toggle`:

```toml
[async]
enable = true
```

It is not vanilla's serial tick: a mob in parallel sees the others as the tick found them. No mob or item is ever
lost or doubled. [docs/easy-async.md](docs/easy-async.md) has every option, what stays serial, and the commands.

## Releases

One workflow, [`easy-server.yml`](.github/workflows/easy-server.yml), builds everything:

- A pull request into `build` checks that the server still compiles for armv7.
- A push to `build` makes a draft release, `server@X.Y.Z`, with the armv7 server build and the facts archive,
  signed with this project's key (`SHA256SUMS` and `SHA256SUMS.sig`). No draft is made unless both build.
  Publish the draft on GitHub, and `./horizon-server` downloads from it.
- Started by hand, it builds the same files as run artifacts, with no release.

A push to `main` runs nothing.

The facts archive is built in CI with Java, from Minecraft files it downloads into a temporary folder; those
files are never published. The server's own copy of Mojang's files comes from Mojang, on the machine that runs it.

## More

- [docs/easy-server.md](docs/easy-server.md): the setup in detail, the wasm std member, and how to add a platform
  (x86-64 Linux and Windows are one entry each, ready to turn on).
- [docs/easy-async.md](docs/easy-async.md): the built-in Async mod's `[async]` section and `/async` commands.
- [docs/hosting.md](docs/hosting.md): upstream Horizon's guide to `horizon-server` itself: `server.toml`, the
  console, backups, the web panel.

The code is Horizon's, under the [GNU LGPL 3.0 or later](LICENSE), with the additions listed in
[docs/easy-server.md](docs/easy-server.md). Minecraft is a trademark of Mojang Synergies AB.
