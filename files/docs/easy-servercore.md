# ServerCore, built in

This server has five of the [ServerCore](https://github.com/Wesley1808/ServerCore) mod's features built
in. It is not a mod: there is nothing to install. It is on by default.

- **Dynamic settings.** The server watches its tick time. When it can't keep up, it lowers the
  chunk-tick distance, the mob caps, the simulation distance and last the view distance, one step at a
  time. When it keeps up again, it raises them back.
- **Chunk-tick distance.** Mobs only spawn naturally in chunks this many chunks or fewer from a player.
- **Entity activation range.** A mob far from every player skips most of its ticks.
- **Item and XP merge radius.** Dropped items and experience orbs merge from further apart, so a farm
  leaves fewer entities on the ground.
- **No moves into unloaded chunks.** A player (or their boat or mount) who would walk into chunks that
  are not loaded yet is sent back until they are.

## Turning it off

It starts with ServerCore's own optimized profile (its `docs/config/OPTIMIZED.md`). To turn it all off, add
this to `server.toml` and restart:

```toml
[server_core_optimize]
enable = false
```

The optimized profile has every feature above on, items merging 2 blocks apart and orbs 3 blocks apart.
Each part can be set back to vanilla on its own, below. Only the dedicated server reads `[server_core_optimize]`, and it reads it at
start. ServerCore's other features (breeding caps, its mob spawning overrides, its commands and its
Java-only optimizations) are not part of this server.

## The keys

| Key | Default | Vanilla | What it does |
|---|---|---|---|
| `enable` | `true` | `false` | Turns everything in the section on or off |
| `item_merge_radius` | `2.0` | `0.5` | How far sideways a dropped item reaches for another to merge with, in blocks (negative: vanilla's) |
| `xp_merge_radius` | `3.0` | `0.5` | How far an experience orb reaches for another, in blocks (negative: vanilla's) |
| `xp_merge_fraction` | `8` | `40` | Two orbs of the same size may merge 1 time in this many (1: always) |
| `prevent_moving_into_unloaded_chunks` | `true` | `false` | Sends back a move into chunks that are not loaded |

A radius may be at most 16 blocks.

### Dynamic settings: `[server_core_optimize.dynamic]`

```toml
[server_core_optimize.dynamic]
enabled = true
target_mspt = 35
default_values = { chunk_tick_distance = 10, mobcap_percentage = 100 }
settings = [
  { setting = "chunk_tick_distance", max = 10, min = 6, increment = 1, interval = 15 },
  { setting = "mobcap_percentage", max = 100, min = 50, increment = 10, interval = 15 },
  { setting = "simulation_distance", max = 10, min = 6, increment = 1, interval = 15 },
  { setting = "chunk_tick_distance", max = 6, min = 2, increment = 1, interval = 15 },
  { setting = "mobcap_percentage", max = 50, min = 30, increment = 10, interval = 15 },
  { setting = "simulation_distance", max = 6, min = 2, increment = 1, interval = 15 },
  { setting = "view_distance", max = 10, min = 5, increment = 1, interval = 150 },
]
```

These are the defaults. After every tick the server takes vanilla's smoothed tick time
(`0.8 × last + 0.2 × this tick`). Once a second it looks at it:

- Above `target_mspt + 5` ms, the first entry in `settings` that can go down goes down by its
  `increment`. An entry can only go down once the entry before it is at its `min`, so the list is
  the order things are given up in.
- Below `target_mspt - 5` ms (and never below 2), the last entry that can go up goes up. An entry can
  only go up once the entry after it is at its `max`, so things come back in the opposite order.
- An entry is only looked at on seconds its `interval` divides (every 15 seconds, the view distance
  every 150). One setting changes at most per check.

The settings are `chunk_tick_distance` (2 to 256), `mobcap_percentage` (0 to 1024: every natural
spawn cap is multiplied by it, and 100 leaves them as they are), `simulation_distance` and
`view_distance` (both 2 to 32 here). ServerCore's own upper-case names (`CHUNK_TICK_DISTANCE`) work too.
Each change is written to the log:

```text
ServerCore: View distance 10 -> 9 (average 52.3 ms a tick, target 35 ms)
```

`default_values` gives a setting's value at start. A setting left out starts at the highest `max` the
list gives it. View and simulation distance left out start at what `server.properties` says, and the
list moves them from there. A view or simulation distance the dynamic settings change is sent to the
players at once, as the management protocol's `serversettings/view_distance/set` does, but it is not
written to `server.properties`: a restart starts from the file again.

With dynamic settings off (`enabled = false`), the values in `default_values` still apply. That is how
to set a fixed chunk-tick distance: `default_values = { chunk_tick_distance = 4 }`.

### Chunk-tick distance

Natural spawning only picks chunks within the chunk-tick distance of a player's chunk (counted as the
larger of the x and z difference, ServerCore's chessboard distance), on top of vanilla's 128-block
rule. A chunk whose middle is within 128 blocks is never more than 8 chunks away, so at 8 or more it
changes nothing; ServerCore's default of 10 changes nothing until the dynamic settings lower it. The
same limit applies to the zombified piglins a nether portal spawns. It doesn't stop random ticks (crop
growth and the like): ServerCore's `chunk-tick-distance-affects-random-ticks` is not part of this
server.

### Entity activation range: `[server_core_optimize.activation_range]`

A mob far from every player skips its tick. It still gets a full tick once every `tick_interval`
ticks, so it never freezes for good, and it wakes up when something happens to it. A skipped tick is
the same as vanilla's tick for a mob past the simulation distance: its despawn check runs, the rest
does not, so a skipped tick never changes what is saved. In a skipped tick its idle time still counts
(vanilla's random despawn reads it), an adult's breeding pause counts down, and a chicken's egg timer
counts down to its last tick, so the egg comes at its next full tick.

| Key | Default | What it does |
|---|---|---|
| `enabled` | `true` | Turns the activation range on or off |
| `tick_new_entities` | `true` | A mob that spawned or was loaded less than 10 seconds ago always ticks |
| `use_vertical_range` | `true` | The range counts on y too, not only on x and z |
| `villager_tick_panic` | `true` | A villager that panics, hides or is in a raid wakes up |
| `villager_work_immunity_after` | `20` | Ticks a villager with work to do must be inactive for before it wakes up to work |
| `villager_work_immunity_for` | `20` | Ticks a villager woken up to work stays awake |
| `excluded_entity_types` | `["minecraft:warden", "minecraft:hopper_minecart", "minecraft:ghast"]` | Mobs that always tick |
| `default_activation_type` | `{ activation_range = 16, tick_interval = 20, wakeup_interval = -1, extra_height_up = false, extra_height_down = false }` | The type of a mob no custom type matches |
| `custom_activation_types` | below | Checked in order: the first that matches a mob is its type |

A type has:

- `activation_range`: how close a player must be, in blocks (0 or less: the type never goes inactive).
- `tick_interval`: an inactive mob still ticks once in this many ticks (negative: never; 0 or 1: the
  type never goes inactive).
- `wakeup_interval`: an inactive mob wakes up for 5 seconds once every this many seconds (negative:
  never).
- `extra_height_up` and `extra_height_down`: with `use_vertical_range`, the mob stays active however
  far above (or below) the player it is.

The default custom types, ServerCore's optimized profile:

| Name | Matches | Range | Tick interval | Wake-up | Above | Below |
|---|---|---|---|---|---|---|
| `raider` | `typeof:raider` | 48 | 20 | 20 s | yes | no |
| `water` | `typeof:water_animal` | 24 | 20 | 60 s | no | no |
| `villager` | `typeof:villager` | 16 | 20 | 30 s | no | no |
| `zombie` | zombie, husk | 16 | 20 | 20 s | yes | no |
| `monster-below` | creeper, slime, magma cube, hoglin | 32 | 20 | 20 s | yes | yes |
| `flying-monster` | ghast, phantom | 48 | 20 | 20 s | yes | no |
| `monster` | `typeof:monster` | 32 | 20 | 20 s | yes | no |
| `animal` | `typeof:animal`, `typeof:ambient` | 16 | 20 | 60 s | no | no |
| `creature` | `typeof:mob` | 24 | 20 | 30 s | no | no |

In TOML a custom type is written flat:

```toml
custom_activation_types = [
  { name = "cows", entity_matcher = ["minecraft:cow"], activation_range = 8, tick_interval = 20, wakeup_interval = -1 },
]
```

Setting `custom_activation_types` replaces the whole list.

An entity matcher is a type id (`minecraft:zombie`, or `zombie` for the `minecraft` namespace), a type
id ending in `*` (`mymod:*` for every type of a mod, `minecraft:pig*` for pig, piglin and piglin
brute), or `typeof:` and a class: `mob`, `monster`, `raider`, `neutral`, `ambient`, `animal`,
`water_animal`, `villager` or `projectile`. The classes are vanilla's: `monster` is every enemy (the
hoglin too), `animal` every mob that grows up from a baby (the villagers and the hoglin too, not the
allay or the tadpole), `water_animal` the squids, the dolphin and the fish, `villager` the villager
and the wandering trader, `ambient` the bat. A mob type from a mod is sorted by its spawn category
(a monster is a `monster`, a creature an `animal`).

How a mob is activated, every tick:

1. A mob whose last activation ran out is activated for 20 ticks when a player that isn't a spectator
   is within its type's range: on x and z (the larger of the two differences, in blocks), and on y
   with `use_vertical_range`. The reach is capped at the view distance × 16 - 8 blocks.
2. Some mobs always tick (below). The rest tick while activated.
3. An inactive mob checks its wake-ups every 20 ticks: its type's `wakeup_interval` (then it stays
   awake 100 ticks), flying or falling (100), a target (20), a panicking or working villager, a
   creeper about to explode (20), effects, a jump or a climb (1), a llama in a caravan (1), a sheared
   sheep (1), a mob whose targeting goals run (that tick).
4. If none wakes it, it still ticks once every `tick_interval` ticks.

These mobs always tick, however far: the wither, the mannequin, the types in `excluded_entity_types`,
a mob that joined less than 10 seconds ago, a hurt mob, a mob on a lead, and what this server never
slows with DAB either: a mob with a target or angry, hurt in the last 2 seconds, floating in a fluid,
in a raid, ridden, riding or carrying a passenger, a tamed mob that isn't sitting, and the farm and
villager tasks DAB lists (breeding, claiming a job site, panicking, a bee carrying pollen, a sheep
grazing and the others in [hosting](hosting.md#mob-ai-far-from-players-entities-dab)). On top of
ServerCore's rules, this server also always ticks a baby or a mob in love, a mob that burns, is dying
or is in water or lava, a tadpole, a skeleton horse trap, a mob in a nether portal or on a portal
cooldown, a mob with a mod's effect, and a mob whose type a mod hears every tick of.

Only mobs take part. Dropped items, experience orbs, arrows and other projectiles, boats, minecarts,
TNT, falling blocks and armor stands always tick.

A mob that skips its tick takes no pushes from the mobs around it, as in ServerCore: otherwise the
pushes would pile up into one big shove at its next full tick.

## With Async, tt20 and mods

- **Async** (`[async]`): a skipped mob gets no turn on the helper threads. Async's own loop treats it
  as it treats a mob past the simulation distance: only its despawn check runs, and with
  `async_spawn` on, that check is shared out too. The mobs that do tick run in parallel as before.
- **tt20** (`[tt20]`): the two don't meet. tt20 shortens the timers of the ticks that run; a skipped
  tick runs none. Babies, the mobs whose growing up tt20 speeds, always tick.
- **Mods**: a mob type a mod hears every tick of (an entity tick event for the type, or a template's
  tick) always ticks, and so does a mob with a mod's effect. A mod's mob despawn event still fires for
  a skipped mob, as for a mob past the simulation distance. The other changes (merging, spawning,
  moves) go through the code mods already hook: an orb merge still asks a mod's `experience_orb_can_merge`.
  To keep a mod's mobs out of the activation range, list them: `excluded_entity_types = ["mymod:*"]`.

## No moves into unloaded chunks

With `prevent_moving_into_unloaded_chunks`, a move that goes along x or z is refused if any chunk
within 3 blocks of the player's box, grown towards the move, is not loaded (Paper's rule, which
ServerCore uses). The player is sent back where they were, facing the way they turned. A boat or a
mount the player drives stays where it is, and the client is told so. Spectators are never stopped.

## Where it differs from ServerCore

- Activation range covers mobs only, not items, orbs, projectiles or vehicles.
- More mobs always tick than in ServerCore (the list above); none tick less.
- A mob's activation is worked out at the start of the mob pass, for every mob at once, so a mob hurt
  by another mob earlier in the same tick wakes up a tick later than in ServerCore.
- A mob is activated the tick a player comes within range. ServerCore looks once a second, so a mob
  can take up to a second there.
- What an inactive mob does in a skipped tick is smaller: its goals don't tick every 20th skipped
  tick (the full tick every `tick_interval` runs them), a baby doesn't grow (babies always tick), and
  a chicken lays its egg at its next full tick, not in a skipped one.
- `villager_work_immunity_after` counts ticks. ServerCore's comment says seconds, but its code
  compares ticks, and this server does what the code does.
- The dynamic settings measure the server thread's tick. With `[regions]` on, a region's own tick time
  is not counted.
- View and simulation distance are held to 2 to 32, the range this server takes.
- Not here: `chunk-tick-distance-affects-random-ticks`, the `exclude_ear` entity tag, `/servercore`,
  `/mobcaps` and `/statistics`, breeding caps, mob spawning overrides, the autosave interval and
  ServerCore's Java-only optimizations.

## In the code

The logic is in files upstream doesn't have: `crates/horizon-core/src/server_core.rs` (the values other
crates read), `crates/horizon-server-files/src/server_core.rs` (the section, its defaults and checks),
`crates/horizon-client/src/mobs/server_core_activation.rs` (the activation range) and
`crates/horizon-client/src/game/runtime/server_core/` (loading the section, the dynamic settings, the
activation range's view of the game). Upstream files get one-line hooks marked `easy-horizon`, each saved as
`patches/<path>.patch`:

| Upstream file | What the hook does |
|---|---|
| `crates/horizon-client/src/entities/item_merge.rs` | The item merge reach |
| `crates/horizon-client/src/entities.rs` | The orbs' merge fraction (`ExperienceOrb::can_merge`) |
| `crates/horizon-client/src/game/items/item_entities.rs` | The orb merge reach |
| `crates/horizon-client/src/game/mobs/natural_spawning.rs` | The chunk-tick distance in `close_enough_for_spawning`, the mob cap percentage on the spawn limits |
| `crates/horizon-client/src/game/blocks/nether_portal.rs` | The chunk-tick distance for portal piglins |
| `crates/horizon-client/src/lan/hub.rs` | A player's move into unloaded chunks |
| `crates/horizon-client/src/game/network/lan_vehicles.rs` | A driven vehicle's move into unloaded chunks |
| `crates/horizon-client/src/game/mobs/creatures/borrowed_tick.rs` | The mobs that skip a tick, and their pushes dropped |
| `crates/horizon-client/src/mobs.rs` | `mod server_core_activation`, `PendingPushes::discard` |
| `crates/horizon-client/src/game/interface/dedicated/mod.rs` | Loads the section at start; the dynamic settings after every tick |
| `crates/horizon-core/src/lib.rs`, `crates/horizon-server-files/src/lib.rs` | The modules |
| `crates/horizon-server-launch/src/config.rs` | Accepts and checks `[server_core_optimize]`; the commented example in the first `server.toml` |

Async's own pass (`game/mobs/async_tick/mobs.rs`) is told which mobs skip the tick. The tests:
`cargo test -p horizon-server-files --lib server_core`, `cargo test -p horizon-core --lib server_core`,
`cargo test -p horizon-client-lib --lib server_core_activation`, and `cargo test -p horizon-client --lib
game::server_core -- --include-ignored` (with `HORIZON_TEST_RESOURCES` set: the last one runs real mob
passes with the activation range off, on, and on with Async).
