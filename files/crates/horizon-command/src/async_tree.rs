//! `/async` on a dedicated server (easy-horizon's built-in Async mod), with the Async mod's own
//! literals: `config toggle|reload|setAsyncEntitySpawn [bool]|setAsyncRandomTicks [bool]|
//! synchronizedEntities [add|remove <entity>]` and `stats [entity [<top> [<ticks>]]]`. The game
//! runs the leaves (`game/mobs/async_tick/commands.rs`).
use super::{Dispatcher, args::ArgType};

/// Changing the settings: the server's operators of level 3 and up.
const ADMINS: u8 = 3;
/// Reading the stats: game masters, as `/tps`.
const GAMEMASTERS: u8 = 2;

pub fn register(d: &mut Dispatcher, root: usize) {
    let base = d.literal(root, "async");
    d.requires(base, GAMEMASTERS);
    d.executes(base, "async.stats");

    let config = d.literal(base, "config");
    d.requires(config, ADMINS);
    let toggle = d.literal(config, "toggle");
    d.executes(toggle, "async.config.toggle");
    let reload = d.literal(config, "reload");
    d.executes(reload, "async.config.reload");
    for (name, id) in [
        ("setAsyncEntitySpawn", "async.config.spawn"),
        ("setAsyncRandomTicks", "async.config.random_ticks"),
    ] {
        let n = d.literal(config, name);
        d.executes(n, id);
        let value = d.argument(n, "value", ArgType::Bool);
        d.executes(value, id);
    }
    let sync = d.literal(config, "synchronizedEntities");
    d.executes(sync, "async.config.sync.list");
    for (name, id) in [
        ("add", "async.config.sync.add"),
        ("remove", "async.config.sync.remove"),
    ] {
        let n = d.literal(sync, name);
        // `minecraft:zombie` or `mymod:*`: the rest of the line, as `:` and `*` end a word.
        let entity = d.argument(n, "entity", ArgType::Greedy);
        d.executes(entity, id);
    }

    let stats = d.literal(base, "stats");
    d.executes(stats, "async.stats");
    let entity = d.literal(stats, "entity");
    d.executes(entity, "async.stats.entity");
    let top = d.argument(entity, "top", ArgType::Integer { min: 1, max: 100 });
    d.executes(top, "async.stats.entity");
    let ticks = d.argument(top, "ticks", ArgType::Integer { min: 1, max: 72_000 });
    d.executes(ticks, "async.stats.entity");
}

#[cfg(test)]
mod tests {
    use crate::{args::Registries, vanilla};

    #[test]
    fn async_has_asyncs_literals_on_a_dedicated_server_only() {
        let admin = Registries {
            permission: 3,
            ..Registries::default()
        };
        let d = vanilla::game_tree(false, false, true);
        let id = |line: &str| d.parse(line, &admin).executable().ok().map(|e| e.1.to_owned());
        assert_eq!(id("async").as_deref(), Some("async.stats"));
        assert_eq!(id("async config toggle").as_deref(), Some("async.config.toggle"));
        assert_eq!(id("async config reload").as_deref(), Some("async.config.reload"));
        assert_eq!(
            id("async config setAsyncEntitySpawn true").as_deref(),
            Some("async.config.spawn")
        );
        assert_eq!(
            id("async config setAsyncRandomTicks").as_deref(),
            Some("async.config.random_ticks")
        );
        assert_eq!(
            id("async config synchronizedEntities add mymod:*").as_deref(),
            Some("async.config.sync.add")
        );
        assert_eq!(
            id("async stats entity 10 200").as_deref(),
            Some("async.stats.entity")
        );
        assert!(vanilla::game_tree(false, false, false).find("async").is_none());
        // Game masters read the stats; only admins change the settings.
        let game_master = Registries {
            permission: 2,
            ..Registries::default()
        };
        assert!(d.parse("async stats", &game_master).executable().is_ok());
        assert!(d.parse("async config toggle", &game_master).executable().is_err());
    }
}
