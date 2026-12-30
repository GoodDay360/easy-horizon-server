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

As in the Java mod, nothing is copied: at the start of each level's mob pass, the mobs that may run in
parallel take their turns in place, on the real mobs, spread over helper threads. Each turn reads the
other mobs as they stood at the start of the tick and writes only its own mob, so turns can't step on
each other. The server thread then goes through the mobs in their usual order and finishes each turn
ahead where it would have happened (its events, deaths, removal). A pass with too little work for the
threads (under about half a millisecond, measured as it runs) stays serial.

The helpers are the game's own `tick-helper` threads, started once and kept for the server's life, at a
lower priority than the server thread, as the Java mod keeps one pool. The server thread takes a share of
the turns too. Mobs are handed out in runs of neighbours (by 4x4-chunk area, and in parts of about a
quarter of a millisecond, as in the Java mod), so no thread is started for any of it.

### Parallel only where it's faster

Each level times its whole mob pass both ways: 40 passes in parallel, 40 serially, then a minute (1200
passes) of whichever was faster per mob, then the other way again for 40 passes, and so on. Parallel has
to be at least 5% faster to be kept. `/async stats` shows which one a level uses and both times, and
`/async config toggle` or `reload` start the measuring afresh.

### What stays serial

- **every pass, while any mod is loaded.** A mod's hooks run only on the server thread, and the hooks a
  mob's turn reaches read state only the server thread holds (the mods' parts tables, the level's and the
  entities' attachments). Upstream's own parallel mob ticking keeps the same rule. `/async stats` says so.
- riders, vehicles and mounts a player controls
- foxes, shulkers and mannequins
- the types on `synchronized_entities`
- a pass in which a lingering potion cloud doses mobs between their turns

Items, experience orbs, TNT, projectiles, minecarts, boats and falling blocks tick as before.

## How it differs from vanilla

As with the mod, a server with `[async]` on is not vanilla's serial tick:

- A mob in parallel sees the other mobs as the tick found them, not as the mobs before it left them.
- Pushes it gets from mobs earlier in the tick land after its turn instead of before.
- Its level-random rolls come from a stream of its own: the same odds, other values.
- When an earlier mob in the tick writes into it directly (breeding, riding, a fish joining a school, a
  pufferfish's sting), the write lands after its turn instead of before.

What stays exact: no mob is ever lost or doubled, every mob takes exactly one turn a tick, and nothing it
drops or spawns is applied twice. Parallel passes are deterministic: the same start gives the same world
every time (passes that switch between parallel and serial while the timing compares them give another,
equally valid one). Saves, the shutdown save and player data are written between ticks, when no
helper thread runs.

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
