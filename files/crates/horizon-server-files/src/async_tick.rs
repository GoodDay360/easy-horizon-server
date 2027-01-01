//! `[async]` (`server.toml`, easy-horizon): the Async mod's settings, built into the server instead
//! of loaded as a mod. Read by both `horizon-server` (which checks the file) and the dedicated game
//! engine (which reads the section itself at start and on `/async config reload`).
//!
//! The whole section is on by default (`enable = true`; `enable = false` turns it off). Every other
//! key starts at the Async mod's own default: entities tick in parallel except the synchronized ones, while
//! parallel spawning and parallel random ticks stay off.

use serde::{Deserialize, Serialize};

/// Async's default `synchronizedEntities`: entity types that always tick on the main thread.
pub const DEFAULT_SYNCHRONIZED: [&str; 3] = [
    "minecraft:tnt",
    "minecraft:item",
    "minecraft:experience_orb",
];

/// `[async]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AsyncTick {
    /// The whole feature. Off by default.
    pub enable: bool,
    /// Helper threads for parallel ticking; `-1` picks them from the machine (Async's `maxThreads`).
    pub max_threads: i32,
    /// Entity types (`namespace:path`) or whole namespaces (`namespace:*`) that tick on the main
    /// thread (Async's `synchronizedEntities`).
    pub synchronized_entities: Vec<String>,
    /// Entity types or namespaces of mods that may tick in parallel. Async keeps every non-vanilla
    /// entity on the main thread unless its class carries `@AsyncCompatible`; this list is that
    /// opt-in for a server operator.
    pub compatible_entities: Vec<String>,
    /// Natural spawning and the despawn checks of mobs out of range on helper threads
    /// (Async's `enableAsyncSpawn`). Off by default.
    pub async_spawn: bool,
    /// Experimental: random ticks of chunks on helper threads (Async's `enableAsyncRandomTicks`).
    /// Off by default.
    pub async_random_ticks: bool,
}

impl Default for AsyncTick {
    fn default() -> Self {
        Self {
            enable: true,
            max_threads: -1,
            synchronized_entities: DEFAULT_SYNCHRONIZED.iter().map(|s| (*s).to_owned()).collect(),
            compatible_entities: Vec::new(),
            async_spawn: false,
            async_random_ticks: false,
        }
    }
}

impl AsyncTick {
    /// Whether every key is still at its default, so a file without the section is written
    /// without it.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The section's own rules, with the key named in the error.
    pub fn check(&self) -> Result<(), String> {
        if self.max_threads < -1 || self.max_threads == 0 {
            return Err("async.max_threads must be -1 (auto) or at least 1".into());
        }
        for (key, list) in [
            ("synchronized_entities", &self.synchronized_entities),
            ("compatible_entities", &self.compatible_entities),
        ] {
            for entry in list {
                if !valid_entry(entry) {
                    return Err(format!(
                        "async.{key}: \"{entry}\" is not an entity id (namespace:path) or a namespace (namespace:*)"
                    ));
                }
            }
        }
        Ok(())
    }

    /// A parsed `[async]` section, checked; the defaults when there was none. The callers parse
    /// `server.toml` themselves (this crate has no TOML parser of its own).
    pub fn checked(section: Option<Self>) -> Result<Self, String> {
        let settings = section.unwrap_or_default();
        settings.check().map_err(|e| format!("[async]: {e}"))?;
        Ok(settings)
    }

    /// How many threads tick in parallel, the server thread included, by Async's rule
    /// (`AsyncConfig.getParallelism`): `max_threads` capped at the machine's logical threads, or
    /// for `-1` the logical threads divided by 1.3 (1.6 on Windows, whose hyperthreads gain less),
    /// one fewer in single player. Never below 1.
    pub fn parallelism(&self, machine: usize, dedicated: bool) -> usize {
        let machine = machine.max(1);
        if self.max_threads > 0 {
            return (self.max_threads as usize).clamp(1, machine);
        }
        let divisor = if cfg!(windows) { 1.6 } else { 1.3 };
        let mut threads = (machine as f64 / divisor) as usize;
        if !dedicated {
            threads = threads.saturating_sub(1);
        }
        threads.max(1)
    }
}

/// Whether `entry` names an entity type (`namespace:path`) or a namespace (`namespace:*`).
pub fn valid_entry(entry: &str) -> bool {
    let Some((namespace, path)) = entry.split_once(':') else {
        return false;
    };
    let ns_ok = !namespace.is_empty()
        && namespace
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'));
    let path_ok = path == "*"
        || (!path.is_empty()
            && path
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/')));
    ns_ok && path_ok
}

/// Whether `id` (`namespace:path`) is named by `list`, exactly or by its namespace (`namespace:*`).
pub fn listed(list: &[String], id: &str) -> bool {
    let namespace = id.split_once(':').map_or(id, |(ns, _)| ns);
    list.iter().any(|entry| {
        entry == id
            || entry
                .strip_suffix(":*")
                .is_some_and(|ns| ns == namespace)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    impl AsyncTick {
        fn from_server_toml(text: &str) -> Result<Self, String> {
            let mut table = toml::from_str::<toml::Table>(text).map_err(|e| e.to_string())?;
            let section = table
                .remove("async")
                .map(|s| s.try_into::<Self>().map_err(|e| format!("[async]: {e}")))
                .transpose()?;
            Self::checked(section)
        }
    }

    #[test]
    fn the_section_is_on_with_asyncs_defaults() {
        let s = AsyncTick::from_server_toml("").unwrap();
        assert!(s.enable);
        assert_eq!(s.max_threads, -1);
        assert_eq!(
            s.synchronized_entities,
            ["minecraft:tnt", "minecraft:item", "minecraft:experience_orb"]
        );
        assert!(!s.async_spawn && !s.async_random_ticks);
        assert!(s.is_default());
    }

    #[test]
    fn disabling_keeps_the_other_defaults() {
        let s = AsyncTick::from_server_toml("[async]\nenable = false\n").unwrap();
        assert!(!s.enable);
        assert!(!s.is_default());
        assert_eq!(s.synchronized_entities.len(), 3);
        assert!(!s.async_spawn);
    }

    #[test]
    fn bad_entries_and_thread_counts_are_refused() {
        assert!(AsyncTick::from_server_toml("[async]\nmax_threads = 0\n").is_err());
        assert!(AsyncTick::from_server_toml("[async]\nmax_threads = -2\n").is_err());
        assert!(
            AsyncTick::from_server_toml("[async]\nsynchronized_entities = [\"zombie\"]\n").is_err()
        );
        assert!(AsyncTick::from_server_toml("[async]\nunknown = 1\n").is_err());
    }

    #[test]
    fn a_namespace_entry_covers_its_types() {
        let list = vec!["minecraft:zombie".to_owned(), "mymod:*".to_owned()];
        assert!(listed(&list, "minecraft:zombie"));
        assert!(!listed(&list, "minecraft:husk"));
        assert!(listed(&list, "mymod:golem"));
        assert!(!listed(&list, "othermod:golem"));
    }

    #[test]
    fn auto_threads_follow_asyncs_rule() {
        let s = AsyncTick::default();
        let divisor = if cfg!(windows) { 1.6 } else { 1.3 };
        assert_eq!(s.parallelism(4, true), (4.0 / divisor) as usize);
        assert_eq!(s.parallelism(1, true), 1);
        assert_eq!(s.parallelism(1, false), 1);
        let fixed = AsyncTick {
            max_threads: 64,
            ..AsyncTick::default()
        };
        assert_eq!(fixed.parallelism(8, true), 8);
    }
}
