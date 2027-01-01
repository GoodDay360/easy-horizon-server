# Easy Horizon Server

An optimized, multithreaded Minecraft: Java Edition server written in Rust, forked from
[Horizon](https://gitlab.com/horizon-rust/horizon). It sets itself up in one command, for the Minecraft version
you pick, and vanilla clients of that version and Horizon clients can join it.

```sh
mkdir my-server && cd my-server
curl -fsSLO https://raw.githubusercontent.com/GoodDay360/easy-horizon-server/main/easy-server
chmod +x easy-server
./easy-server start
```

That one file (about 23 KB) is all you need: there is no need to clone this repository on the server. The
first start asks whether you agree to the [Minecraft EULA](https://aka.ms/MinecraftEULA), downloads this
repository's server build for the newest Minecraft version it has a release for, and that version's client jar
from Mojang, sets it up and runs it, with its console in your terminal. Ctrl-C stops it and saves the world.
Later starts skip the setup and run at once.

To set up another Minecraft version, name it once; the server remembers it:

```sh
./easy-server setup --version 26.4.1
./easy-server start
```

`./easy-server versions` lists the versions there is a release for.

Everything goes into `easy-server-data/` beside the script. A clone of the repository is only needed to build
or change the server; the script works from a clone too, and keeps its data in `.local/easy-server` there.

This is an unofficial fork of Horizon. It isn't made by or affiliated with the Horizon team, Mojang or Microsoft.

## Where it runs

| Machine | How it sets up |
|---|---|
| armv7 Linux (Raspberry Pi OS 32-bit and similar boards) | This repository's armv7 server build, in Rust only: no Java |
| arm64 Linux (64-bit Raspberry Pi OS), x86-64 Linux, Windows, macOS | Not supported yet: the script says so and stops |

The armv7 build needs glibc 2.35 or newer (Raspberry Pi OS bookworm and newer), plus `curl`, `tar` and
`sha256sum`.

## Why this fork

Horizon is Minecraft: Java Edition rewritten in Rust. This fork keeps the game as upstream has it and adds four
things for people who run a server:

- **Setup in one command.** `./easy-server` downloads this repository's server build and Mojang's files,
  checks them against the release's checksums, sets them up and runs the server. There is no Java to install
  and no repository to clone. It is built first for small machines, such as a Raspberry Pi on 32-bit Raspberry
  Pi OS.
- **Mob ticking on more than one core.** Parallel mob ticking is built in, so a server with
  many mobs spreads their turns across the CPU instead of running them all on the server thread. It keeps
  working with mods loaded.
- **Timers that keep up with a slow server.** On a machine that can't hold 20 TPS, digging, eating, bows and
  the like take as long as they would at 20 TPS, when `[tt20]` is on.
- **Settings that give way under load.** With `[server_core_optimize]` on, the server lowers its view,
  simulation and spawning distances and mob caps when it can't keep up, lets far mobs skip ticks, merges
  dropped items from further apart and stops players walking into unloaded chunks (ServerCore's features).

Our changes live in files of their own (`files/`) and in small patches to upstream files (`patches/`), so the
fork can keep pulling Horizon's updates. [docs/easy-async-upstream.md](docs/easy-async-upstream.md) explains
how that works for Async.

## Parallel mob ticking (Async)

Parallel mob ticking is built into the server, with its `/async` commands. It is on by default. To turn it off,
add this to `server.toml`, or run `/async config toggle`:

```toml
[async]
enable = false
```

Mobs take their turns in place on several cores, with no copies; each level checks that
parallel is actually faster on its machine and stays serial where it isn't. Mobs tick in parallel with mods
loaded too: a mod's hook still runs only on the server thread, which answers each call a helper hands it. That
covers damage, healing, despawning, target changes, mod effects, mod entity parts and block parts. Only
`living_breathe` can't be handed over, and a level stays serial while a mod listens to it. It is not vanilla's
serial tick: a mob in parallel sees the others as the tick found them. No mob or item is ever lost or doubled. [docs/easy-async.md](docs/easy-async.md) has
every option, what stays serial, and the commands.

## Timers that keep up with a slow server (tt20)

The tt20 mod's behaviour is built in too, with its `/tt20` commands. It is on by default. To turn it off, add
this to `server.toml`, or run `/tt20 toggle`:

```toml
[tt20]
enable = false
```

Below 20 TPS it shortens what is counted in ticks, or adds the ticks the server missed, so digging, eating,
bows, item cooldowns, effects, growing up, portals, sleeping, fluids and random ticks take about as long as at
20 TPS. It doesn't make a tick faster, and at 20 TPS it changes nothing. [docs/easy-tt20.md](docs/easy-tt20.md)
has every key, the commands, and where it differs from tt20.

## ServerCore's optimizations (server_core_optimize)

Five of the ServerCore mod's features are built in too. They are on by default, with ServerCore's own optimized
profile. To turn them all off, add this to `server.toml` and restart:

```toml
[server_core_optimize]
enable = false
```

What they do:

- **Dynamic settings.** When the average tick goes over 40 ms, the chunk-tick distance, the mob caps, the
  simulation distance and last the view distance go down one step at a time, and they come back once ticks
  are under 30 ms.
- **Activation range.** A mob far from every player (16 to 48 blocks, by kind) skips its tick, with a full
  tick once a second and wake-ups when something happens to it.
- **Merging.** Dropped items merge 2 blocks apart (vanilla 0.5), experience orbs 3 blocks apart and more often.
- **No moves into unloaded chunks.** A player is held back until the chunks ahead are loaded.

Each part can be set back to vanilla on its own. It works with mods, Async and tt20.
[docs/easy-servercore.md](docs/easy-servercore.md) has every key, how each part works and where it differs
from ServerCore.

## Minecraft versions and updates

Each release is for one Minecraft version, and its tag says which, with our own patch number for it:
`server@<Minecraft version>-p<patch>`, for example `server@26.4.1-p2` or `server@27.0.0-p1`. Each version
counts its patches on its own, so an older version still gets fixes after a newer one is out.

| Command | What it installs |
|---|---|
| `./easy-server setup` or `start`, the first time | The newest patch of the newest version |
| `./easy-server setup --version V`, the first time | The newest patch of version V |
| `./easy-server start`, later | Nothing: it runs what is installed |
| `./easy-server update` | The newest patch of the server's own version |
| `./easy-server update --version V` | Moves the server to version V, after backing up the world |

Stop the server before an update. A move to another version refuses an older version than the server has (a
world played in a newer version isn't meant to go back), backs up every world into its `backups/` folder, then
installs the new release and makes new game files. `setup` and `start` never change the version: given another
one, they stop and name the `update` command. [docs/easy-server.md](docs/easy-server.md) has the details,
including how a fix for an older version is released.

The first releases, `server@1.0.0` to `server@1.0.2`, came before this tag scheme. The script reads them as
releases for Minecraft 26.4.1, older than its first `-p` patch. If you have the old script, `horizon-server`,
replace it with `easy-server`: it can't follow the new tags. `easy-server` uses the old `horizon-server-data`
folder as it is.

## What the first start does on armv7

1. Picks the release (above) from this repository's published releases.
2. Downloads its `easy-horizon-server-linux-armv7.tar.gz` and checks it against the release's `SHA256SUMS`. It
   holds `horizon-server`, `horizon-engine` (the game, built without audio or controllers),
   `horizon-wasm-std.wasm` (for wasm mods), `horizon-prepare` and `easy-horizon-files`.
3. Downloads the release's facts archive, `horizon-facts-<version>.zip`, checked the same way. It holds tables
   computed from Minecraft (block states, collision shapes, models, world generation data), not Mojang's code,
   assets or jars.
4. Downloads that Minecraft version's client jar and asset index from Mojang, each checked against the SHA-1
   the release was built with.
5. Makes the game files from them with `horizon-prepare assemble`.
6. Checks the files and puts them in place with `horizon-server import-resources`.
7. Writes `server.toml` and starts the server.

Steps 2 to 6 run again only after `update` installs a new release.

## Commands

| Command | What it does |
|---|---|
| `./easy-server start` | Sets up what is missing, then runs the server with its console |
| `./easy-server start --background` | The same, in the background |
| `./easy-server setup` | Sets up without starting |
| `./easy-server update` | The newest patch for the server's Minecraft version (stop the server first) |
| `./easy-server update --version V` | Moves the server to Minecraft version V (stop the server first) |
| `./easy-server versions` | The Minecraft versions there is a release for, newest first |
| `./easy-server stop`, `status`, `logs`, `restart`, `backup` | The server's own commands |
| `./easy-server whitelist`, `op`, `deop`, `ban`, `pardon` | Manage players |
| `./easy-server cmd say hi` | A console command for the running server |

Options (each one also works as `--option=value`):

| Option | Meaning |
|---|---|
| `--version V` | The Minecraft version, for example `26.4.1`. Read by `setup` and `start` the first time, and by `update` |
| `--name NAME` | The server's name (default: My server) |
| `--player NAME` | Who may join; repeat it for more players. The first one is an operator |
| `--offline` | Don't check Minecraft accounts: anyone can join under any name |
| `--open` | No whitelist |
| `--seed SEED` | The new world's seed |
| `--port N` | The port (default 25565); works on every start |
| `--accept-eula` | Agree to the Minecraft EULA without being asked (or set `HORIZON_EULA=true`) |

An offline server (`--offline`) lets anyone in under any name: keep it on your own network or a tailnet, or share
the address only with people you trust.

## Where everything is kept

Everything goes into one data folder: `easy-server-data` beside the script (`horizon-server-data` if the old
script made one there), `.local/easy-server` when you run the script from a clone of the repository, or the
folder `HORIZON_SERVER_HOME` names.

```text
<data folder>/
  minecraft-version    the Minecraft version this folder is set up for
  release              the release its programs came from, for example server@26.4.1-p2
  bin/                 horizon-server, horizon-engine, horizon-prepare, easy-horizon-files, horizon-wasm-std.wasm
  cache/               the downloads: the facts archive and Mojang's client jar and assets
  servers/My server/   one server (its name is --name):
    server.toml        the settings you edit
    server.properties  written from server.toml before every start: don't edit it
    world/             the world
    resources/         the game files made on the first start
    easy-server-release   the release the game files were made from
    logs/latest.log    the log
    backups/           automatic and manual backups
    whitelist.json, ops.json, banned-players.json, ...   vanilla's player lists
```

To move the server to another machine, copy the whole data folder. To start from scratch, delete
`servers/<name>/` (the world goes with it).

## Settings: `server.toml`

The first start writes `server.toml` from the start options (`--name`, `--player`, `--offline`, `--open`,
`--seed`, `--port`). After that, `server.toml` is the one file to change; the start options have no effect any
more, except `--port`, which updates it on every start. Before every start the server writes vanilla's
`server.properties` from it, so edit `server.toml`, never `server.properties`.

Changes apply when the server starts again: `./easy-server restart`, or stop and start it. `[async]` and
`[tt20]` are the exceptions: `/async config ...` and `/tt20 toggle` change them while the server runs and write
them back into the file.

| Section | What it holds |
|---|---|
| `[server]` | `port`, `motd`, `max_players`, `online_mode`, `whitelist`, `view_distance`, `simulation_distance`, `bind` |
| `[world]` | The world folder's `name`, `seed`, `game_mode`, `difficulty`, `hardcore`, `level_type` |
| `[properties]` | Any other `server.properties` key, spelled as vanilla spells it (`spawn-protection = 16`, RCON) |
| `[engine]` | `restart_on_crash`, `low_memory`, and the paths of the game program and its files (leave them empty) |
| `[backups]` | Where backups go, how often (`every = "6h"`), how many are kept |
| `[panel]` | The built-in web panel's address, `127.0.0.1:8130` (this computer only); `""` turns it off |
| `[api]` | The control API that `stop`, `status` and `cmd` talk to; on `127.0.0.1` by default |
| `[async]` | Parallel mob ticking, on by default ([docs/easy-async.md](docs/easy-async.md)) |
| `[tt20]` | Timers that keep up with a slow server, on by default ([docs/easy-tt20.md](docs/easy-tt20.md)) |
| `[server_core_optimize]` | ServerCore's optimizations, on by default ([docs/easy-servercore.md](docs/easy-servercore.md)) |

The file the first start writes lists every key with a comment, and the optional sections (`[async]`,
`[tt20]`, `[server_core_optimize]`, `[regions]`, `[anticheat]` and the rest) as commented-out examples. Every key is described in
[docs/hosting.md](docs/hosting.md) (section 4) and [docs/api/server-reference.md](docs/api/server-reference.md).
`horizon-server` checks the file when it starts and refuses one with an unknown key or a bad value, naming it.

## Running it from a panel or a service

A hosting panel (Pterodactyl, Pelican, AMP and the like), a process manager or a container needs two commands,
run in the folder that holds the script:

```sh
# Install, and later update (run it with the server stopped). On an empty folder it sets everything up.
./easy-server update --accept-eula --name server --version <Minecraft version>

# Start. It stays in the foreground and downloads nothing once installed.
./easy-server start --name server --port <port>
```

| | |
|---|---|
| Minecraft version | Give `--version` to the install command only, from the panel's own setting. Left empty (no `--version`), a new server gets the newest version and an existing one keeps its own. Changing the setting and running the install command again moves the server to that version, after a backup. Don't put `--version` in the start command: a start with another version than the server has stops with an error |
| Version list | `./easy-server versions` prints one line per version with a release, newest first, the version in the first column, for a panel's drop-down. It runs on any machine |
| Server name | Any name, the same in both commands. `server` gives the folder `easy-server-data/servers/server/` |
| Data folder | `easy-server-data` beside the script, wherever the script is. `HORIZON_SERVER_HOME=<folder>` puts it elsewhere, for example on the panel's persistent storage |
| Console | Each line on stdin is a console command (`say hi`, `op Alex`, `list`). The log goes to stdout and `logs/latest.log`. With no stdin (a service, a detached container), the server just runs |
| Ready line | `Done (1.234s)! For help, type "help"`: match `)! For help, type ` |
| Stop | Send `stop` on stdin (what panels do). `horizon-server` also stops cleanly on SIGTERM, SIGINT (Ctrl-C) or SIGHUP, and each one saves the world first. The script runs it in a subshell, so the signal must reach it: systemd and Ctrl-C send it to every process, while a container whose PID 1 is the script needs `docker run --init` or the `stop` command. Give a big world a minute to save before a hard kill; SIGKILL doesn't save |
| Port | 25565 TCP by default. `--port` sets it on every start, so a panel's port allocation always wins |
| EULA | `--accept-eula`, or `HORIZON_EULA=true` (for a panel's checkbox). With neither and no terminal to ask, the install stops and says why |
| Other first-install settings | `--player NAME`, `--offline`, `--open`, `--seed SEED` on the install command; after that `server.toml` holds them |
| Errors | The script exits non-zero and prints `easy-server: <what went wrong and what to do>` on stderr |
| Needs | `bash`, `curl`, `tar` and `sha256sum` (or `shasum`); internet for install and update. Install and update download only **published** releases of this repository |
| Crashes | The supervisor (`horizon-server`) restarts the game by itself (`[engine] restart_on_crash`) |

The machine must be one there is a server build for, armv7 Linux for now. Most panels run on x86-64 or arm64,
so they need a build for that machine first; one is an entry in the build scripts
([docs/easy-server.md](docs/easy-server.md), "Adding a platform"). On any other machine the install command
stops with `isn't supported yet`.

**systemd**, on the Raspberry Pi itself. Save this as `/etc/systemd/system/horizon.service`, with your user and
the folder that holds the script:

```ini
[Unit]
Description=Easy Horizon Server
After=network-online.target
Wants=network-online.target

[Service]
User=pi
WorkingDirectory=/home/pi/my-server
Environment=HORIZON_EULA=true
ExecStart=/home/pi/my-server/easy-server start
# SIGTERM stops the server cleanly; saving a big world takes a moment.
TimeoutStopSec=120
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

Then `sudo systemctl enable --now horizon`. `journalctl -u horizon -f` shows the log, and
`./easy-server cmd say hi` sends a console command to it. To update, `sudo systemctl stop horizon`, then
`./easy-server update`, then `sudo systemctl start horizon`.

## Releases

One workflow, [`easy-server.yml`](.github/workflows/easy-server.yml), builds everything:

- A pull request into `build` checks that the server still compiles for armv7, and runs shellcheck and
  `tools/ci/easy_server_test.sh` on `./easy-server`.
- A push to `build` makes a draft release, `server@<Minecraft version>-p<patch>`, with the armv7 server build
  and the facts archive, signed with this project's key (`SHA256SUMS` and `SHA256SUMS.sig`). The version is the
  one `research-lock.json` pins in that commit; the patch is the next one for that version, or the draft that is
  already open for it. No draft is made unless both build. Publish the draft on GitHub, and `./easy-server`
  downloads from it.
- A push to a `build/<Minecraft version>` branch does the same for an older version, to ship a fix for it
  after main has moved on.
- Started by hand, it builds the same files as run artifacts, with no release.

A push to `main` runs nothing.

The facts archive is built in CI with Java, from Minecraft files it downloads into a temporary folder; those
files are never published. The server's own copy of Mojang's files comes from Mojang, on the machine that runs it.

## More

- [docs/easy-server.md](docs/easy-server.md): the setup in detail, versions and tags, panels, the script's
  tests, the wasm std member, and how to add a platform
  (x86-64 Linux and Windows are one entry each, ready to turn on).
- [docs/easy-async.md](docs/easy-async.md): parallel mob ticking's `[async]` section and `/async` commands.
- [docs/easy-tt20.md](docs/easy-tt20.md): the `[tt20]` section and `/tt20` commands.
- [docs/easy-servercore.md](docs/easy-servercore.md): the `[server_core_optimize]` section.
- [references.md](references.md): the mods and projects this fork took ideas from.
- [docs/hosting.md](docs/hosting.md): upstream Horizon's guide to `horizon-server` itself: `server.toml`, the
  console, backups, the web panel.

The code is Horizon's, under the [GNU LGPL 3.0 or later](LICENSE), with the additions listed in
[docs/easy-server.md](docs/easy-server.md). Minecraft is a trademark of Mojang Synergies AB.
