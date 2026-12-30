# Async, built in

This server has the [Async](https://github.com/AxalotLDev/Async) mod's parallel ticking built in. It is
not a mod: there is nothing to install, and it works on the armv7 build. It is off until you turn it on.

## Turning it on

Add this to `server.toml` and restart, or run `/async config toggle` in the console:

```toml
[async]
enable = true
```

Every other key starts at the Async mod's default:

| Key | Default | What it does |
|---|---|---|
| `enable` | `false` | The whole feature |
| `max_threads` | `-1` | Threads for parallel ticking, the server thread included. `-1` takes the machine's logical threads divided by 1.3 (1.6 on Windows) |
| `synchronized_entities` | `["minecraft:tnt", "minecraft:item", "minecraft:experience_orb"]` | Entity types (`namespace:path`) or whole namespaces (`namespace:*`) that keep the serial tick |
| `compatible_entities` | `[]` | Mod entity types or namespaces allowed to tick in parallel. Async keeps every mod entity serial unless the mod marks it compatible; this list is that mark for an operator |
| `async_spawn` | `false` | The despawn checks of mobs past the simulation distance on helper threads |
| `async_random_ticks` | `false` | Experimental in Async. Accepted here, not used yet |

`horizon-server` checks the section when it starts and refuses a bad value, as for any other section.

## What runs in parallel

At the start of each level's mob pass, the turns of the mobs that may run in parallel are worked out on
helper threads, each on a copy of its mob. The server thread then goes through the mobs in their usual
order and puts each finished copy in its place. A pass with too little work for the threads (under about
half a millisecond, measured as it runs) stays serial.

These always keep the serial tick:

- the mob types a mod hooks the ticks of, and mobs with a mod's potion effect (Async keeps modded
  entities on the main thread too); the other types stay parallel
- riders, vehicles and mounts a player controls
- foxes, shulkers and mannequins
- the types on `synchronized_entities`, and mod types not on `compatible_entities`
- a pass in which a lingering potion cloud doses mobs between their turns
- every mob, while a mod listens to one of the few hooks a parallel turn can't notice: a mod
  block's `block_step_on`, `mob_despawn`, `can_continue_sleeping` or `apply_effect_tick`; or while
  a mod gives entities parts. `/async stats` names the hook.

Mod code only runs on the server thread, and a parallel turn must never skip it. So a turn worked out
ahead runs with a tripwire: if it reaches any hook a mod listens to (damage, healing, deaths, loot,
targeting, speed, friction, jumps, falls, breathing, ladders, path types, a mod block's step, fall,
bounce or inside, and the rest), the turn is thrown away whole and the mob takes its normal serial
turn, where the mod is called as usual. A mod that hears damage or deaths sends back just the mobs
it would hear that tick; the rest stay parallel. A mod that hooks none of these (chat, commands,
blocks, items, maps) leaves parallel ticking on.

When more than half of a level's parallel turns trip in one pass (a mod hears something nearly
every mob does, like its speed), the helpers did that work for nothing. The level then stays serial
for 20 ticks and tries again; each time it trips that much again the wait doubles, up to 1200 ticks
(a minute). A pass that mostly runs in parallel resets it, and so do `/async config toggle` and
`reload`. `/async stats` shows the wait.

Items, experience orbs, TNT, projectiles, minecarts, boats and falling blocks tick as before.

## How it differs from vanilla

As with the mod, a server with `[async]` on is not vanilla's serial tick:

- A mob in parallel sees the other mobs as the tick found them, not as the mobs before it left them.
- Pushes it gets from mobs earlier in the tick land after its turn instead of before.
- Its level-random rolls come from a stream of its own: the same odds, other values.

What stays exact: no mob is ever lost or doubled, and nothing it drops or spawns is applied twice. If an
earlier mob in the tick writes into a mob directly (breeding, riding, a fish joining a school, a
pufferfish's sting), that mob's parallel turn is thrown away and it takes its serial turn instead. Saves,
the shutdown save and player data are written between ticks, when no helper thread runs.

## Commands

The same literals as the mod. `config` needs permission level 3, `stats` level 2.

| Command | What it does |
|---|---|
| `/async config toggle` | Turns Async on or off, at once |
| `/async config reload` | Reads `server.toml`'s `[async]` again |
| `/async config setAsyncEntitySpawn [true\|false]` | Shows or sets `async_spawn` |
| `/async config setAsyncRandomTicks [true\|false]` | Shows or sets `async_random_ticks` |
| `/async config synchronizedEntities` | Lists `synchronized_entities` |
| `/async config synchronizedEntities add <entity>` | Adds `minecraft:zombie` or `mymod:*` |
| `/async config synchronizedEntities remove <entity>` | Removes one |
| `/async stats` | Whether Async is on, its options, the mob count, the threads, and per level why the last pass stayed serial or how many turns a mod's hook sent back |
| `/async stats entity [<top>]` | Mobs per level, how many ticked in parallel and how many were redone serially; with `<top>`, the commonest types |
| `/async stats entity <top> <ticks>` | Records each type's turn time for `<ticks>` ticks |

A command that changes a setting also writes it into `server.toml`'s `[async]` section and leaves the
rest of the file as it was. The mod answers a recording to the player who started it. Here the report goes
to the server log when the ticks are over, and the next `/async stats` shows it.

## When the server hangs

The watchdog's crash report also has the stack of every Async helper thread that was running, after the
server thread's. On armv7 no thread's stack can be read, the server thread's included, so the report
names the helpers without their stacks.
