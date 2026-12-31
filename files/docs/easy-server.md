# Easy Horizon server in one command

From a clone of this repository, or with only the `easy-server` script:

```sh
./easy-server start
```

The first start asks whether you agree to the [Minecraft EULA](https://aka.ms/MinecraftEULA), sets everything
up for the newest Minecraft version there is a release for, and runs the server with its console on your
terminal. Ctrl-C stops it (it saves first). Later starts find everything in place and run at once, with no
downloads.

To pick the version:

```sh
./easy-server setup --version 26.4.1     # or --version=26.4.1
./easy-server start
```

The data folder remembers the version, so `start`, `update` and the other commands use it without being told
again.

## Versions and releases

Every release of this project is for one Minecraft version, and its tag says which, plus our own patch number
for that version:

```text
server@<Minecraft version>-p<patch>        for example server@26.4.1-p1, server@26.4.1-p2, server@27.0.0-p1
```

Each Minecraft version counts its patches on its own. When main has moved on to a newer Minecraft version, an
older one can still get a fix: it becomes the next patch of that version (`server@26.4.1-p3`), and servers on
that version get it with `./easy-server update`.

| Command | Which release it takes |
|---|---|
| `setup` or `start`, first time, no `--version` | The newest patch of the newest Minecraft version |
| `setup` or `start`, first time, `--version V` | The newest patch of V |
| `start` later | Nothing: it runs what is installed |
| `update` | The newest patch of the version the server has |
| `update --version V` | The newest patch of V: moves the server to V |
| `versions` | Lists every version with a release, newest first, and marks the server's |

Only published releases count. A draft is never downloaded.

### Moving to another Minecraft version

```sh
./easy-server stop
./easy-server update --version 27.0.0
./easy-server start
```

`update --version` with another version than the server has:

1. Refuses while any server in the data folder is running.
2. Refuses a version older than the server's: a world played in a newer version isn't meant to be opened in
   an older one. To go back, restore a backup made before the move, or set up a new data folder.
3. Backs up every server in the data folder first, with `horizon-server backup`, into its `backups/` folder
   (`<time>-before-27-0-0.zip`).
4. Installs the new release's programs and facts archive, downloads that version's client jar from Mojang,
   and makes new game files for every server.

`setup --version` or `start --version` with another version than the server has does nothing and names the
`update` command to run instead, so a typo can't move a world.

### The first releases

`server@1.0.0`, `server@1.0.1` and `server@1.0.2` came before this scheme. All three are for Minecraft
26.4.1, and the script reads them that way: they rank below `server@26.4.1-p1`, so `update` moves a server on
one of them to the newest 26.4.1 patch, and while they are the only releases, `setup` installs `server@1.0.2`.

The script used to be called `horizon-server` and downloaded GitHub's "Latest" release, with Minecraft 26.4.1
written into it. That old script can't follow the new tags. Replace it with `easy-server` (the download
command is in the README). The new script finds the old data folder, `horizon-server-data`, by itself, counts
it as 26.4.1, and starts it without downloading anything. The first `update` then installs the newest 26.4.1
patch.

## What setup does

On armv7 Linux (Raspberry Pi OS 32-bit and similar boards), with no Java:

1. Reads the list of published releases from GitHub's API (one request a page; GitHub allows 60 an hour from
   one address) and picks the release, as in the table above.
2. Downloads `easy-horizon-server-linux-armv7.tar.gz` from that release and checks it against the release's
   `SHA256SUMS`. It holds `horizon-server`, `horizon-engine`, `horizon-wasm-std.wasm`, `horizon-prepare` and
   `easy-horizon-files`.
3. Downloads the release's facts archive, `horizon-facts-<version>.zip`, checked the same way. It holds the
   tables Horizon computes from Minecraft ([prepare-without-java.md](prepare-without-java.md)): no Mojang
   code, assets or jars. A facts archive only fits the programs of its own release, so both always come from
   the same tag.
4. `easy-horizon-files fetch` downloads the client jar and asset index of the version the programs were built
   for from Mojang, each checked against the SHA-1 that `research-lock.json` pinned at build time.
5. `horizon-prepare assemble` makes the game files from the facts archive and the client jar, in Rust.
6. `horizon-server import-resources` checks them and puts them in the server's `resources/` folder, and the
   server folder gets `easy-server-release`, the tag its game files came from.
7. `horizon-server init` writes `server.toml`.

After `update` installs a new release, steps 2 and 3 run once and steps 4 to 6 run for every server of the data folder. The armv7
build needs glibc 2.35 or newer (Raspberry Pi OS bookworm and newer).

Other machines (x86-64 Linux, Windows, macOS) aren't supported yet: the script says so and stops. Each one
needs its own server bundle first (see "Adding a platform" below).

## The data folder

`easy-server-data` beside the script, `horizon-server-data` when that is there from before the rename,
`.local/easy-server` in a checkout, or the folder `HORIZON_SERVER_HOME` names.

```text
<data folder>/
  minecraft-version    the Minecraft version the folder is set up for (26.4.1)
  release              the release its programs came from (server@26.4.1-p2)
  bin/                 the programs of that release
  cache/facts/<tag>/   that release's facts archive
  cache/minecraft/     Mojang's client jar and assets
  servers/<name>/      one server per --name; all of them use the same programs and version
```

## Commands

| Command | What it does |
|---|---|
| `start` | Sets up what is missing, then runs the server in the foreground |
| `start --background` | The same, in the background |
| `setup` | Sets up without starting |
| `update` | The newest patch for the server's version; stop the server first |
| `update --version V` | Moves the server to Minecraft V; stop the server first |
| `versions` | The Minecraft versions with a release |
| `stop`, `status`, `logs`, `restart`, `backup` | Passed to `horizon-server` |
| `whitelist`, `op`, `deop`, `ban`, `pardon` | Passed to `horizon-server` |
| `cmd COMMAND...` | A console command for the running server, for example `cmd say hi` |

Options: `--version V`, `--name NAME`, `--player NAME` (repeatable; the first one is an operator),
`--offline`, `--open` (no whitelist), `--seed SEED`, `--port N`, `--accept-eula`. Each one also works as
`--option=value`. `--name`, `--player`, `--offline`, `--open` and `--seed` are read when a server is first set
up; `server.toml` keeps them after that. `--port` works on every start. `HORIZON_EULA=true` agrees to the EULA
the same way `--accept-eula` does, for scripts. The commands passed to `horizon-server` take `--name` too, to
pick a server other than `My server`.

## Running it from a panel or another tool

Any tool that runs a program in a folder can run it: a hosting panel, systemd, a container, a script. It needs
two commands.

| | |
|---|---|
| Install and update | `./easy-server update --accept-eula --name server [--version V]`. On an empty folder it sets everything up; on one that is set up it installs the newest patch, or moves to V. Run it with the server stopped |
| Start | `./easy-server start --name server --port <port>`. It stays in the foreground and downloads nothing once set up |
| Minecraft version | Pass `--version` to the install command only. Left out, a new server gets the newest version and an existing one keeps its own. `start --version` with another version than the server's stops with an error, so don't put it in the start command |
| Choices for a version list | `./easy-server versions`: one line per version, newest first, the version in the first column. It works on any machine, also one the server can't run on |
| Data folder | `easy-server-data` beside the script, wherever the script is. `HORIZON_SERVER_HOME=<folder>` puts it elsewhere, for example on the tool's persistent storage |
| Console | Each line on stdin is a console command (`say hi`, `op Alex`, `list`). The log goes to stdout and `logs/latest.log` |
| Ready line | `Done (1.234s)! For help, type "help"`: match `)! For help, type ` |
| Stop | Send `stop` on stdin. `horizon-server` also stops cleanly on SIGTERM, SIGINT or SIGHUP, and saves the world first. The script runs it in a subshell, so the signal must reach it: systemd and Ctrl-C send it to every process, while a container whose PID 1 is the script needs `docker run --init` or the `stop` command |
| EULA | `--accept-eula`, or `HORIZON_EULA=true`. With neither and no terminal to ask, the first setup stops and says why |
| Errors | The script exits non-zero and prints one line, `easy-server: <what went wrong and what to do>`, on stderr |
| Needs | `bash`, `curl`, `tar`, `sha256sum` (or `shasum`), and internet for install and update |

The name `server` is only an example, so the folder is `servers/server/` instead of `servers/My server/`;
any name works, as long as both commands use the same one.

## The wasm std member

`horizon-wasm-std.wasm` is the standard library that wasm mods link against when the game loads them. It sits
beside `horizon-engine` in the bundle, built by `cargo horizon-mod wasm-std` with the pinned toolchain in
`tools/ci/rust-version`. Without it the server runs, but wasm mods don't load.

## How the releases are built

- `tools/ci/easy_server_bundle.sh armv7` cross-builds the bundle on an Ubuntu 22.04 runner with Ubuntu's
  `gcc-arm-linux-gnueabihf`, then starts each program under `qemu-arm` as a check.
- `tools/ci/easy_facts.sh` builds the facts archive on an Ubuntu runner with JDK 25: it downloads the pinned
  Minecraft files into a temporary folder (never published), prepares them with the Java exporters, and packs
  the tables with `horizon-prepare pack-facts`.

One workflow, `easy-server.yml`, runs them, and what it runs depends on the event:

- A pull request into `build` or a `build/<version>` branch: `easy_server_bundle.sh armv7 --check` (a cross
  `cargo check` that catches code which only compiles on 64-bit), and shellcheck plus
  `tools/ci/easy_server_test.sh` on the script. No release. A push to `main` runs nothing.
- A push to `build` or `build/<version>`: a draft release. The server bundle and the facts archive are built
  and signed together; no draft is made unless both build. Publish the draft on GitHub by hand.
- Started by hand: the bundle and the facts archive only, kept as run artifacts, with no release.

The draft's tag: the Minecraft version comes from `research-lock.json` (`minecraft.version`) in the commit
that is built. While the newest release for that version is still a draft, the push replaces that draft's
files; otherwise it gets the next patch number after the newest published one, starting at `p1`.

To ship a fix for an older Minecraft version, branch `build/<version>` from that version's last release tag,
commit the fix, and push the branch:

```sh
git switch -c build/26.4.1 server@26.4.1-p2
# commit the fix
git push origin build/26.4.1           # draft server@26.4.1-p3
```

That works from releases made with this workflow (the `server@<version>-p<N>` ones). The commits of
`server@1.0.0` to `server@1.0.2` have the old workflow, which doesn't build `build/*` branches.

The script ignores GitHub's "Latest" marker, so it doesn't matter which release has it when an older version
gets a patch.

## Testing the script

```sh
tools/ci/easy_server_test.sh
```

It runs `./easy-server` against a release mirror it makes in a scratch folder (stub programs, a tag list, and
`file://` releases), with nothing downloaded: setup with and without `--version`, start, a patch update, a
cross-version move with its backup, the refusals (running server, older version, unknown version), an old
`horizon-server-data` folder, and the `server@1.0.x` tags. It runs on Linux, macOS and Git Bash on Windows.
The variables it uses (`EASY_HORIZON_RELEASES`, `EASY_HORIZON_DOWNLOAD`, `EASY_SERVER_PLATFORM`) are for
tests and mirrors; `EASY_HORIZON_REPO` points the script at another fork's releases.

## Adding a platform

The game-files steps are the same on every platform; only the programs differ. To give another platform the
Rust-only route:

1. Add its entry to `tools/ci/easy_server_bundle.sh` (commented examples for x86-64 Linux and Windows are there).
2. Add it to the `server` and `check` matrices in `easy-server.yml`, with the runner it builds on.
3. Uncomment or add its line in the bundle table near the top of `./easy-server`.

That platform then sets up like armv7.
