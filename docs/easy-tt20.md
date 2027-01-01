# tt20, built in

This server has the [tt20](https://github.com/snackbag/tt20) mod's behaviour built in. It is not a
mod: there is nothing to install. It is on by default.

When the server runs below 20 ticks a second (TPS), everything counted in ticks takes longer in real
time. At 12 TPS a player eats for 2.7 seconds instead of 1.6. tt20 shortens those timers, or applies
the ticks the server missed on top, so they take about as long as at 20 TPS. It only hides the
symptoms: a slow tick stays as slow, mobs still move once a tick and redstone runs at the same speed.
At 20 TPS it changes nothing.

## Turning it off

Add this to `server.toml` and restart, or run `/tt20 toggle` in the console:

```toml
[tt20]
enable = false
```

Every other key starts at tt20's own default. Only the dedicated server reads `[tt20]`.

## How it measures

After every tick the server notes the time. The gap between two tick ends (the wait between ticks
included) is that tick's length, and 1000 / length is its TPS, at most 20. The server keeps the last
40, and the TPS the timers use is their average. A tick longer than
50 ms also leaves missed ticks: a 125 ms tick misses 1.5. The whole ones are applied during the next
tick and the fraction carries over.

A timer of `t` ticks becomes `t × TPS / 20`, rounded up, never below 1. An amount per tick, such as a
dig's progress, becomes `x × 20 / TPS`.

## The keys

| Key | Default | What it does below 20 TPS |
|---|---|---|
| `enable` | `true` | Turns all of the accelerations below on or off (tt20's own default is off) |
| `block_breaking_acceleration` | `true` | A dig progresses faster, but never breaks a block on its first tick |
| `eating_acceleration` | `true` | Eating, drinking and other uses take less time (not bows and crossbows) |
| `potion_effect_acceleration` | `true` | Effects tick once more for each missed tick |
| `fluid_acceleration` | `true` | Water and lava flow with a shorter delay |
| `pickup_acceleration` | `true` | A dropped item's pickup delay loses the missed ticks too |
| `portal_acceleration` | `true` | Standing in a nether portal counts the missed ticks too |
| `sleeping_acceleration` | `true` | A sleeping player's counter adds the missed ticks, so the night skips sooner |
| `bow_acceleration` | `true` | A bow reaches full power sooner |
| `crossbow_acceleration` | `true` | A crossbow charges in less time |
| `random_tickspeed_acceleration` | `true` | Random ticks (crops, grass, leaves) run at a higher `randomTickSpeed` |
| `mob_timer_acceleration` | `true` | Babies grow up and breeding pauses end sooner |
| `warden_acceleration` | `true` | A warden's dig-back-down cooldown is shorter |
| `shrieker_acceleration` | `true` | A sculk shrieker's shriek is shorter, so its warning comes sooner |
| `iframe_acceleration` | `true` | The hurt cooldown after a hit is shorter |
| `item_cooldown_acceleration` | `true` | Ender pearl, chorus fruit, shield and other item cooldowns are shorter |
| `tnt_acceleration` | `false` | Primed TNT burns its fuse faster |
| `block_entity_acceleration` | `false` | Experimental in tt20: block entities (furnaces, hoppers, brewing stands, spawners) tick once more for each missed tick |
| `block_entity_mask_type` | `"whitelist"` | `"whitelist"`: only the blocks in the mask are sped up. `"blacklist"`: all but those |
| `block_entity_mask` | `["*:*"]` | Block ids for `block_entity_acceleration`. `*` stands for a whole namespace or path: `"minecraft:*"`, `"*:hopper"` |
| `vanilla_lagback` | `true` | `false`: a player's move that is too quick is dropped instead of sent back |
| `server_watchdog` | `true` | `false`: the watchdog never stops a server whose tick hangs |

`vanilla_lagback` and `server_watchdog` apply even with `enable = false`, as in tt20. Leave them at
`true` unless you know why you want them off: the first lets a cheating client move further than it
should without being sent back, and the second lets a hung server stay hung.

Random ticks, fluids and block entities make the server do more work in each tick, so a server that is
already slow gets a little slower with them on. The rest only changes numbers and costs nothing.

## Commands

| Command | Who | What it does |
|---|---|---|
| `/tt20` | everyone | Says that tt20 is built in and whether it is on |
| `/tt20 tps` | everyone | The last tick's TPS, the 40-tick average, the TPS the timers use, and the missed ticks |
| `/tt20 status` | everyone | Every key's value, the TPS line, the last tick's length and the missed ticks |
| `/tt20 toggle` | level 3 | Turns `enable` on or off, at once, and writes it into `server.toml` |
| `/tt20 reload` | level 2 | Reads `[tt20]` from `server.toml` again |

## Where it differs from tt20

The behaviour was taken from tt20 0.9.4 and written again for this server; no code was copied. These
parts differ on purpose:

- **Time of day.** tt20 has `time-acceleration`, but on Minecraft 26.x it changes nothing: vanilla's
  `ServerLevel.tickTime` works out the new game time before tt20's change and writes it after. This
  server has no such key.
- **Automatic updater.** tt20 asks its site for new versions. This server never does, so there is no
  key for it.
- **Held uses.** tt20 also shortens the 72000-tick use of things held until let go (tridents, shields,
  spears). That time decides nothing, and if the TPS changes during the hold, the count of ticks the
  item has been held jumps. Here those uses keep their time.
- **Bow power.** tt20 lets a bow's power go above a full pull, so its arrows fly faster than a full
  pull's and are no critical hit. Here the power stops at a full pull.
- **The hurt cooldown.** tt20 changes every `10.0` in `hurtServer`, which includes the number the
  shield statistic is multiplied by. Here only the cooldown's threshold and its length change.
- **Pickup delay.** tt20 also counts down an item's endless pickup delay (32767). Here such an item
  stays where it is.
- **`randomTickSpeed`.** tt20 changes the game rule's value wherever it is read, so `/gamerule
  randomTickSpeed` shows the sped-up value. Here only the random ticks see it.
- **A timer of 0.** tt20 turns a 0-tick timer into 1. Here a 0 stays 0.
- **The TPS timers use.** tt20 takes the lower of the last tick's TPS and the 40-tick average. Then one
  slow tick, such as an autosave, makes every timer that starts in the next tick as short as it can
  be: a bite started right after it is eaten at once, and an item cooldown or the hurt cooldown lasts a
  single tick. Here the timers use the 40-tick average, which one slow tick barely moves; the ticks it
  missed are still made up for.
- **Block entities.** Moving pistons and shulker box lids tick on their own paths in this server, so
  `block_entity_acceleration` does not speed them up. Potent sulfur geysers are not sped up either.
- **A paused server.** The meter takes a reading after every turn of the server loop, paused ones too,
  so the first tick after a pause is not one long tick to make up for.

## Saves

tt20 changes how many ticks a timer lasts, never what a save holds. Every value it touches stays in
its vanilla range (an age moves toward 0 and stops there, a delay never goes below 0), so a world
saved with tt20 on loads the same with it off or in vanilla.

## How it hooks into the game

The logic lives in files of our own:

- `crates/horizon-core/src/tt20.rs`: the settings every crate reads, the TPS meter and tt20's math.
- `crates/horizon-server-files/src/tt20.rs`: the `[tt20]` section and its check.
- `crates/horizon-client/src/game/runtime/tt20/`: loading and saving `[tt20]`, `/tt20`, and the tests.
- `crates/horizon-command/src/tt20_tree.rs`: the `/tt20` command tree.

Each timer's own code calls it in a line or two, marked `// easy-horizon:`, in these upstream files:
`horizon-core/src/lib.rs`, `horizon-server-files/src/lib.rs`, `horizon-server-launch/src/config.rs`,
`horizon-command/src/lib.rs` and `tree_extra.rs`, and in `horizon-client`: `game.rs` (cooldowns,
sleeping), `items/hand.rs` (digging), `items/item_use.rs` (use time, bow), `items/crossbow.rs`,
`interface/chat.rs` (random ticks), `interface/dedicated/mod.rs` (start, meter, watchdog),
`administration/commands/mod.rs`, `network/lan_actions/guest_body.rs` (player effects),
`blocks/block_entity_ticks.rs`, `mobs/dragon.rs`, and in its library part `mobs/ai.rs` (mob effects,
age), `mobs.rs` (mob hurt cooldown), `mobs/warden_brain.rs`, `entities.rs` (pickup), `nether_portal.rs`
and `lan/hub.rs` (lagback); `horizon-world/src/level/fluids.rs`, `level/sculk.rs` and
`living_hurt.rs` (player hurt cooldown); and `horizon-gameplay/src/tnt.rs`.
