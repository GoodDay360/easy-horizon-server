# References

Mods, projects and other work this fork took ideas from. Add an entry whenever a feature here starts from
someone else's idea, before it ships.

Each entry says what was taken and how. "Behaviour" means we read what the original does and wrote our own
code for this engine. No code is copied unless the entry says so.

## Async

- Source: https://github.com/AxalotLDev/Async (branch `26.3`, read at commit `77dc3ab`)
- Author: AxalotLDev
- License: GPL-3.0
- What we took: parallel entity ticking. That covers which entities stay on the main thread, grouping by
  4x4-chunk section, tasks of about 250 us, the thread count rule (`max_threads = -1` is cores / 1.3, or
  cores / 1.6 on Windows), the default `synchronized_entities` list, the `async_spawn` and
  `async_random_ticks` options, and the `/async config ...` and `/async stats ...` commands with Async's own
  names.
- How: behaviour, rewritten in Rust for Horizon's mob loop. Async makes the game's shared structures
  concurrent with mixins. Here mobs tick in place on Horizon's helper pool, and mod hooks are handed back to
  the server thread through a relay.
- Where: `[async]` in `server.toml`, [docs/easy-async.md](docs/easy-async.md),
  `crates/horizon-client/src/game/mobs/async_tick/`, `crates/horizon-threads/src/relay.rs`.

## tt20

- Source: https://github.com/snackbag/tt20 (read at commit `eaee7a9051`, version 0.9.4)
- Author: snackbag
- License: none given in the repository, so its code is not reused here
- What we took: shortening tick-counted timers below 20 TPS and applying missed ticks on top, tt20's TPS
  measure (the lower of the last tick's TPS and the 40-tick average), its math (`ticks × TPS / 20`, rounded
  up, at least 1), the list of things it speeds up, each option's default, the block entity mask, and the
  `/tt20`, `tps`, `status`, `toggle` and `reload` commands with tt20's permissions.
- How: behaviour, written again in Rust for Horizon from what tt20's mixins change. Where tt20 does
  something that is a bug or does nothing on Minecraft 26.x, this server does not copy it
  ([docs/easy-tt20.md](docs/easy-tt20.md), "Where it differs from tt20").
- Where: `[tt20]` in `server.toml`, [docs/easy-tt20.md](docs/easy-tt20.md), `crates/horizon-core/src/tt20.rs`,
  `crates/horizon-server-files/src/tt20.rs`, `crates/horizon-client/src/game/runtime/tt20/`.
