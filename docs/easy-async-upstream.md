# Async and upstream updates

How the built-in Async mod sits on top of upstream Horizon, so that pulling upstream (`./sync-main.sh`) stays a
small job: what is ours, which upstream files it touches, and what to do when a patch stops applying or upstream
grows a feature that overlaps.

## What is ours

All of Async's logic lives in files upstream doesn't have, copied in whole from `files/`:

| File | What it holds |
|---|---|
| `crates/horizon-client/src/game/mobs/async_tick/mod.rs` | Settings (`[async]`), thread count, the watchdog's helper list, saving into `server.toml` |
| `crates/horizon-client/src/game/mobs/async_tick/mobs.rs` | The turns ahead, run in place on the tick-helper pool, and what the loop finishes of them |
| `crates/horizon-client/src/game/mobs/async_tick/choose.rs` | Timing parallel against serial passes and keeping the faster |
| `crates/horizon-client/src/game/mobs/async_tick/stats.rs` | What `/async stats` reports |
| `crates/horizon-client/src/game/mobs/async_tick/commands.rs` | The `/async` commands |
| `crates/horizon-command/src/async_tree.rs` | The `/async` command tree |
| `crates/horizon-server-files/src/async_tick.rs` | The `[async]` section: keys, defaults, checks |
| `crates/horizon-threads/src/relay.rs` | The relay: a helper's call run on the server thread while the helper waits (with its deadlock and Miri-checked tests), and `OwnerOnly` |
| `docs/easy-async.md`, this file | Docs |

An upstream pull never conflicts with these. If upstream renames something they use, the build fails in our file
and the fix is there.

## The hooks in upstream files

Each upstream file Async touches has one patch in `patches/<its path>.patch`, made against the upstream base:

| Upstream file | What the hook does |
|---|---|
| `crates/horizon-client/src/game/mobs/creatures/borrowed_tick.rs` | The mob loop: lends the pass its mobs mutably for the turns ahead, checks a mob ticked ahead where it stood at the pass's start, skips what its turn already did (equipment tick, block changes), and installs its result at its place |
| `crates/horizon-client/src/game/items/potions/cloud_tick.rs` | `has_due`: whether a lingering cloud doses mobs this pass |
| `crates/horizon-client/src/game/administration/commands/mod.rs` | Routes `/async` |
| `crates/horizon-client/src/game/interface/dedicated/mod.rs` | Loads `[async]` at start; helper stacks in the watchdog's report |
| `crates/horizon-command/src/lib.rs`, `tree_extra.rs` | Registers the `/async` tree |
| `crates/horizon-mod-api-gen/src/dispatch.rs` | Wraps every generated `dispatch_*` body in `relay(...)`: through the mod API's relay slot where `easy_relay` is set, plain code otherwise (the generator's own probes) |
| `crates/horizon-mod-vocab/build.rs` | Sets `easy_relay` for the mod API's own build |
| `crates/horizon-mod-vocab/src/runtime.rs`, `__private.rs` | The relay slot (`relay_dispatch`, `set_owner_call`): where dispatch runs its listeners; runs them in place until something is installed |
| `crates/horizon-threads/src/lib.rs` | `pub mod relay;` |
| `crates/horizon-server-files/src/lib.rs` | `mod async_tick` |
| `crates/horizon-server-launch/src/config.rs` | Accepts and checks `[async]`; the commented example in the first `server.toml` |

The hooks carry an `easy-horizon` comment, except three one-line ones that name Async themselves (`mod async_tree;`,
`pub mod async_tick;` and the `"async."` command route). `grep -rn -e easy-horizon -e async_t crates` finds them all.

## When a patch stops applying

`./sync-main.sh` stops at the first patch that fails and names its file. Then:

1. Look at what upstream changed in that file (`git diff <old upstream> <new upstream> -- <file>`).
2. Put our hook back by hand in the new upstream version. Each hook is a few lines with an `easy-horizon` comment
   that says what it's for.
3. Make the patch again against the new upstream base: `git diff <new upstream> -- <file> > patches/<file>.patch`.
   Diff against upstream, not against `main`: `main` already has the patches in it.
4. Build and run `cargo test -p horizon-client --lib async_tick`, `cargo test -p horizon-threads --lib
   relay`, `cargo test -p horizon-mod-vocab --lib` and `cargo test -p horizon-mod-api-gen`.

The one file likely to need this often is `borrowed_tick.rs`, upstream's mob loop: it holds the most hook lines
and upstream works on it.

## When upstream changes something Async depends on

- **Mods and the mob turn.** While any mod is loaded, every pass is serial (`mods_keep_serial` in
  `mobs.rs`), the same rule as upstream's `mods_hook_turns` in `creatures/mob_islands.rs`. If upstream
  ever lets its own mob lanes run with mods (a deferred-hook route), that work shows what Async needs too.
- **The mob loop's checks before a turn.** A mob ticked ahead is checked through `held_at` (its column at
  the pass's start). A new check upstream adds before the turn that reads the mob's position, or that
  changes the mob before its turn, needs the same treatment in `borrowed_tick.rs`.
- **Upstream ships its own parallel mob ticking** (mob islands turned on, or something new). Async stays separate
  under `[async]` and off by default, so the two never run at once unless both are turned on. If upstream's covers
  what Async does, turn Async off and drop it: delete the files above and the patches, and nothing of upstream's
  changes.
- **The tick-helper pool** (`horizon_client::parallel::par_map_on`, `par_chunks_mut_on`, `helper_lanes`). Async
  runs its turns there. If upstream changes those, the build fails in `run_jobs` and `free_retired` in `mobs.rs`.
