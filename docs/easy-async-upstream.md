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
| `crates/horizon-threads/src/relay.rs` | The relay: a helper's call run on the server thread while the helper waits, served between the server thread's own work too; data lent to the server thread for the calls (`owner_scope`); `OwnerOnly`; deadlock and Miri-checked tests |
| `crates/horizon-client/src/game/mobs/async_tick/owner_calls.rs` | The rest of what a turn ahead hands the server thread: the goal host (entity parts' goals and behaviors, event views), the despawn event before a turn, the block contacts that get the turn's level, and the contacts a turn leaves for its batch, queued back at the mob's place |
| `crates/horizon-gameplay/src/api_values/block_state_easy.rs` | The block state index lent to the helpers for a pass, and which parts listen to a block, asked of the server thread once per block and part |
| `crates/horizon-client/src/game/mobs/async_tick/mod_tests.rs` | Two probe mods in parallel passes: the damage, heal and effect hooks, then the routed ones (despawn, target changes, an entity part's goal, block parts, a canceled tick). Every call on the server thread, the same calls as serially, writing the level's real attachments |
| `docs/easy-async.md`, this file | Docs |

An upstream pull never conflicts with these. If upstream renames something they use, the build fails in our file
and the fix is there.

## The hooks in upstream files

Each upstream file Async touches has one patch in `patches/<its path>.patch`, made against the upstream base:

| Upstream file | What the hook does |
|---|---|
| `crates/horizon-client/src/game/mobs/creatures/borrowed_tick.rs` | The mob loop: lends the pass its mobs mutably for the turns ahead, checks a mob ticked ahead where it stood at the pass's start, skips what its turn already did (equipment tick, block changes, the despawn event), and installs its result at its place; tells the pass which mobs a mod's pre-tick event canceled |
| `crates/horizon-gameplay/src/api_values/block_state.rs` | `mod easy` (`block_state_easy.rs`), and the two part checks go through it |
| `crates/horizon-client/src/game/native_hooks/bounce_restitution.rs` | Binds the block contact and restitution hooks through `async_tick::contact_hooks` / `restitution_hooks`, which hand the parts that get a level to the server thread |
| `crates/horizon-client/src/game/items/potions/cloud_tick.rs` | `has_due`: whether a lingering cloud doses mobs this pass |
| `crates/horizon-client/src/parallel.rs` | `par_chunks_mut_relayed`: `par_chunks_mut_on` where the server thread serves relayed calls between its own chunks and until the helpers finish |
| `crates/horizon-client/src/health.rs` | `DamageLevel::with_hooks`, `with_block_registries`, `swap_attachments`: a helper's level with the relaying damage hooks, and the level's attachments lent to the server thread for the calls |
| `crates/horizon-client/src/game/administration/commands/mod.rs` | Routes `/async` |
| `crates/horizon-client/src/game/interface/dedicated/mod.rs` | Loads `[async]` at start; helper stacks in the watchdog's report |
| `crates/horizon-command/src/lib.rs`, `tree_extra.rs` | Registers the `/async` tree |
| `crates/horizon-mod-api-gen/src/dispatch.rs` | Wraps every generated `dispatch_*` body in `relay(...)`: through the mod API's relay slot where `easy_relay` is set, plain code otherwise (the generator's own probes) |
| `crates/horizon-mod-vocab/build.rs` | Sets `easy_relay` for the mod API's own build |
| `crates/horizon-mod-vocab/src/runtime.rs`, `__private.rs` | The relay slot (`relay_dispatch`, `set_owner_call`): where dispatch runs its listeners; runs them in place until something is installed. Tests only: `install_for_every_thread`, mods every thread sees, as a server's |
| `crates/horizon-mod-vocab/src/parts/shared.rs`, `parts/registration_access.rs` | Tests only: the parts of mods installed for every thread (`TEST_PARTS_EVERY_THREAD`), so helper threads see a test's parts as a server's |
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

- **Mods and the mob turn.** A helper's turn hands every mod hook it reaches to the server thread: the
  damage hooks through `TURN_DAMAGE`, the mob hooks through `ProxyMobHooks`, the mod effects through
  `ProxyModEffects` (in `mobs.rs`), the goal host, the despawn event and the block contacts that get a
  level through `owner_calls.rs`, and every generated `dispatch_*` through the relay slot. A block part's
  gate reads the block state index the helpers borrow, and asks the server thread which parts listen
  (`block_state_easy.rs`). The one hook that can't be handed over is in `SERIAL_HOOKS`
  (`living_breathe`, answered in a transaction over the whole game); a pass is serial while a mod listens
  to it. A new hook upstream adds to the mob turn needs one of these: a slot in `TURN_DAMAGE`,
  `ProxyMobHooks`, `ProxyModEffects` or `ProxyGoalHost` if it comes through their traits (a new trait
  method fails to compile there), a field in `contact_hooks` if it is a block contact (a new field fails
  to compile too), nothing if it is a generated `dispatch_*` reading only its arguments, and a line in
  `SERIAL_HOOKS` if it reads state only the server thread holds, mutably. A new per-thread table a hook
  reads (like the parts table) has to be lent or asked of the server thread the same way. Upstream's own
  mob lanes stay serial with mods (`mods_hook_turns` in `creatures/mob_islands.rs`).
- **The mob loop's checks before a turn.** A mob ticked ahead is checked through `held_at` (its column at
  the pass's start). A new check upstream adds before the turn that reads the mob's position, or that
  changes the mob before its turn, needs the same treatment in `borrowed_tick.rs`.
- **Upstream ships its own parallel mob ticking** (mob islands turned on, or something new). Async stays separate
  under `[async]` (on by default), so the two run at once only if upstream's is turned on too: turn one off. If upstream's covers
  what Async does, turn Async off and drop it: delete the files above and the patches, and nothing of upstream's
  changes.
- **The tick-helper pool** (`horizon_client::parallel::par_map_on`, `par_chunks_mut_on`, `helper_lanes`). Async
  runs its turns there. If upstream changes those, the build fails in `run_jobs` and `free_retired` in `mobs.rs`.
