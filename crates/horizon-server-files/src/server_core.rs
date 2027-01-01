//! `[server_core_optimize]` (`server.toml`, easy-horizon): ServerCore's optimizations
//! (github.com/Wesley1808/ServerCore), built into the server instead of loaded as a mod. Read by both
//! `horizon-server` (which checks the file) and the dedicated game engine (which reads the section
//! itself at start).
//!
//! The whole section is on by default (`enable = true`; `enable = false` turns it off). Every other
//! key starts at
//! the value of ServerCore's own optimized profile (`docs/config/OPTIMIZED.md` in its repository),
//! under the same names with `_` for `-`: dynamic settings on, entity activation range on, moves into
//! unloaded chunks refused, items merging 2 blocks apart and experience orbs 3 blocks apart. Each part
//! can be turned back to vanilla on its own. ServerCore's other features (breeding caps, mob spawning
//! overrides, its Java-only optimizations) are not part of this section.
use serde::{Deserialize, Serialize};

/// `[server_core_optimize]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerCore {
    /// The whole section. On by default; `false` leaves the game as vanilla has it.
    pub enable: bool,
    /// How far sideways a dropped item reaches for others to merge with, in blocks (vanilla 0.5;
    /// negative: vanilla's).
    pub item_merge_radius: f64,
    /// How far an experience orb reaches for others to merge with, in blocks (vanilla 0.5;
    /// negative: vanilla's).
    pub xp_merge_radius: f64,
    /// The chance two orbs of one size may merge is 1 in this (vanilla 40).
    pub xp_merge_fraction: u32,
    /// A player's (or their vehicle's) move into chunks that are not loaded is sent back.
    pub prevent_moving_into_unloaded_chunks: bool,
    /// `[server_core_optimize.dynamic]`.
    pub dynamic: Dynamic,
    /// `[server_core_optimize.activation_range]`.
    pub activation_range: ActivationRange,
}

impl Default for ServerCore {
    fn default() -> Self {
        Self {
            enable: true,
            item_merge_radius: 2.0,
            xp_merge_radius: 3.0,
            xp_merge_fraction: 8,
            prevent_moving_into_unloaded_chunks: true,
            dynamic: Dynamic::default(),
            activation_range: ActivationRange::default(),
        }
    }
}

/// One of ServerCore's dynamic settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    #[serde(alias = "MOBCAP_PERCENTAGE")]
    MobcapPercentage,
    #[serde(alias = "CHUNK_TICK_DISTANCE")]
    ChunkTickDistance,
    #[serde(alias = "SIMULATION_DISTANCE")]
    SimulationDistance,
    #[serde(alias = "VIEW_DISTANCE")]
    ViewDistance,
}

impl Setting {
    pub const ALL: [Setting; 4] = [
        Setting::MobcapPercentage,
        Setting::ChunkTickDistance,
        Setting::SimulationDistance,
        Setting::ViewDistance,
    ];

    /// The lowest and highest value it may take (ServerCore's `DynamicSetting` bounds, with view and
    /// simulation distance held to the 2 to 32 this server takes).
    pub fn bounds(self) -> (u32, u32) {
        match self {
            Setting::MobcapPercentage => (0, 1024),
            Setting::ChunkTickDistance => (2, 256),
            Setting::SimulationDistance | Setting::ViewDistance => (2, 32),
        }
    }

    /// Its value when nothing sets one (ServerCore's `DynamicSetting` defaults).
    pub fn default_value(self) -> u32 {
        match self {
            Setting::MobcapPercentage => 100,
            _ => 10,
        }
    }

    /// The name `/servercore`-style output and the log use (ServerCore's own wording).
    pub fn label(self) -> &'static str {
        match self {
            Setting::MobcapPercentage => "Mobcap percentage",
            Setting::ChunkTickDistance => "Chunk-tick distance",
            Setting::SimulationDistance => "Simulation distance",
            Setting::ViewDistance => "View distance",
        }
    }
}

/// `dynamic.default_values`: each setting's value at start. One left out starts at the highest `max`
/// the list gives it (its default if none does); view and simulation distance left out keep
/// `server.properties`' until the list changes them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DefaultValues {
    #[serde(alias = "MOBCAP_PERCENTAGE", skip_serializing_if = "Option::is_none")]
    pub mobcap_percentage: Option<u32>,
    #[serde(alias = "CHUNK_TICK_DISTANCE", skip_serializing_if = "Option::is_none")]
    pub chunk_tick_distance: Option<u32>,
    #[serde(alias = "SIMULATION_DISTANCE", skip_serializing_if = "Option::is_none")]
    pub simulation_distance: Option<u32>,
    #[serde(alias = "VIEW_DISTANCE", skip_serializing_if = "Option::is_none")]
    pub view_distance: Option<u32>,
}

impl Default for DefaultValues {
    fn default() -> Self {
        Self {
            mobcap_percentage: Some(100),
            chunk_tick_distance: Some(10),
            simulation_distance: None,
            view_distance: None,
        }
    }
}

impl DefaultValues {
    pub fn get(&self, setting: Setting) -> Option<u32> {
        match setting {
            Setting::MobcapPercentage => self.mobcap_percentage,
            Setting::ChunkTickDistance => self.chunk_tick_distance,
            Setting::SimulationDistance => self.simulation_distance,
            Setting::ViewDistance => self.view_distance,
        }
    }
}

/// One step of `dynamic.settings`: the setting moves by `increment` between `min` and `max`, at most
/// once every `interval` seconds (0: never).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicEntry {
    pub setting: Setting,
    pub max: u32,
    pub min: u32,
    pub increment: u32,
    pub interval: u32,
}

impl DynamicEntry {
    const fn new(setting: Setting, max: u32, min: u32, increment: u32, interval: u32) -> Self {
        Self {
            setting,
            max,
            min,
            increment,
            interval,
        }
    }

    /// `max` held to the setting's bounds (ServerCore's `SettingImpl.max`).
    pub fn bounded_max(&self) -> u32 {
        self.max.min(self.setting.bounds().1)
    }

    /// `min` held to the setting's bounds (ServerCore's `SettingImpl.min`).
    pub fn bounded_min(&self) -> u32 {
        self.min.max(self.setting.bounds().0)
    }
}

/// `[server_core_optimize.dynamic]`: settings lowered while the server is overloaded and raised
/// again once it keeps up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Dynamic {
    pub enabled: bool,
    /// The average milliseconds a tick to aim for: settings go down above `target_mspt + 5` and up
    /// below `target_mspt - 5`.
    pub target_mspt: u32,
    pub default_values: DefaultValues,
    /// Lowered from the first to the last, raised from the last to the first.
    pub settings: Vec<DynamicEntry>,
}

impl Default for Dynamic {
    fn default() -> Self {
        use Setting::*;
        Self {
            enabled: true,
            target_mspt: 35,
            default_values: DefaultValues::default(),
            settings: vec![
                DynamicEntry::new(ChunkTickDistance, 10, 6, 1, 15),
                DynamicEntry::new(MobcapPercentage, 100, 50, 10, 15),
                DynamicEntry::new(SimulationDistance, 10, 6, 1, 15),
                DynamicEntry::new(ChunkTickDistance, 6, 2, 1, 15),
                DynamicEntry::new(MobcapPercentage, 50, 30, 10, 15),
                DynamicEntry::new(SimulationDistance, 6, 2, 1, 15),
                DynamicEntry::new(ViewDistance, 10, 5, 1, 150),
            ],
        }
    }
}

/// How an entity of a type is activated: how close a player must be, how often it ticks while
/// inactive, and how often it wakes up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActivationType {
    /// Blocks (on x and z, and on y with `use_vertical_range`) a player must be within.
    pub activation_range: i32,
    /// An inactive entity still ticks once every this many ticks (negative: never; 0 or 1: the type
    /// is never made inactive).
    pub tick_interval: i32,
    /// An inactive entity wakes up for 5 seconds once every this many seconds (negative: never).
    pub wakeup_interval: i32,
    /// With `use_vertical_range`, it stays active however far above the player it is.
    pub extra_height_up: bool,
    /// With `use_vertical_range`, it stays active however far below the player it is.
    pub extra_height_down: bool,
}

impl Default for ActivationType {
    fn default() -> Self {
        Self::new(16, 20, -1, false, false)
    }
}

impl ActivationType {
    const fn new(range: i32, tick: i32, wakeup: i32, up: bool, down: bool) -> Self {
        Self {
            activation_range: range,
            tick_interval: tick,
            wakeup_interval: wakeup,
            extra_height_up: up,
            extra_height_down: down,
        }
    }
}

/// A named activation type and the entities it is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomActivationType {
    pub name: String,
    /// Entity matchers (see [`check_matcher`]); one matching is enough.
    pub entity_matcher: Vec<String>,
    pub activation_range: i32,
    pub tick_interval: i32,
    pub wakeup_interval: i32,
    #[serde(default)]
    pub extra_height_up: bool,
    #[serde(default)]
    pub extra_height_down: bool,
}

impl CustomActivationType {
    /// Its range, intervals and heights, as the default type has them.
    pub fn activation(&self) -> ActivationType {
        ActivationType {
            activation_range: self.activation_range,
            tick_interval: self.tick_interval,
            wakeup_interval: self.wakeup_interval,
            extra_height_up: self.extra_height_up,
            extra_height_down: self.extra_height_down,
        }
    }
}

/// `[server_core_optimize.activation_range]`: mobs far from every player skip most of their ticks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActivationRange {
    pub enabled: bool,
    /// Entities that joined the level (spawned or loaded) less than 10 seconds ago tick, whatever
    /// their type.
    pub tick_new_entities: bool,
    /// The range is checked on y too, not only on x and z.
    pub use_vertical_range: bool,
    /// A panicking villager (or one hiding or in a raid) wakes up.
    pub villager_tick_panic: bool,
    /// Ticks a villager with work to do must be inactive for before it wakes up to work. ServerCore's
    /// comment says seconds; its code counts ticks, and so does this server.
    pub villager_work_immunity_after: i32,
    /// Ticks a villager woken up to work stays awake.
    pub villager_work_immunity_for: i32,
    /// Entity matchers that are never made inactive.
    pub excluded_entity_types: Vec<String>,
    /// The type of an entity no custom type matches.
    pub default_activation_type: ActivationType,
    /// Checked in order: the first that matches an entity is its type.
    pub custom_activation_types: Vec<CustomActivationType>,
}

impl Default for ActivationRange {
    fn default() -> Self {
        let custom = |name: &str, matchers: &[&str], a: ActivationType| CustomActivationType {
            name: name.to_owned(),
            entity_matcher: matchers.iter().map(|m| (*m).to_owned()).collect(),
            activation_range: a.activation_range,
            tick_interval: a.tick_interval,
            wakeup_interval: a.wakeup_interval,
            extra_height_up: a.extra_height_up,
            extra_height_down: a.extra_height_down,
        };
        Self {
            enabled: true,
            tick_new_entities: true,
            use_vertical_range: true,
            villager_tick_panic: true,
            villager_work_immunity_after: 20,
            villager_work_immunity_for: 20,
            excluded_entity_types: [
                "minecraft:warden",
                "minecraft:hopper_minecart",
                "minecraft:ghast",
            ]
            .map(str::to_owned)
            .to_vec(),
            default_activation_type: ActivationType::default(),
            custom_activation_types: vec![
                custom(
                    "raider",
                    &["typeof:raider"],
                    ActivationType::new(48, 20, 20, true, false),
                ),
                custom(
                    "water",
                    &["typeof:water_animal"],
                    ActivationType::new(24, 20, 60, false, false),
                ),
                custom(
                    "villager",
                    &["typeof:villager"],
                    ActivationType::new(16, 20, 30, false, false),
                ),
                custom(
                    "zombie",
                    &["minecraft:zombie", "minecraft:husk"],
                    ActivationType::new(16, 20, 20, true, false),
                ),
                custom(
                    "monster-below",
                    &[
                        "minecraft:creeper",
                        "minecraft:slime",
                        "minecraft:magma_cube",
                        "minecraft:hoglin",
                    ],
                    ActivationType::new(32, 20, 20, true, true),
                ),
                custom(
                    "flying-monster",
                    &["minecraft:ghast", "minecraft:phantom"],
                    ActivationType::new(48, 20, 20, true, false),
                ),
                custom(
                    "monster",
                    &["typeof:monster"],
                    ActivationType::new(32, 20, 20, true, false),
                ),
                custom(
                    "animal",
                    &["typeof:animal", "typeof:ambient"],
                    ActivationType::new(16, 20, 60, false, false),
                ),
                custom(
                    "creature",
                    &["typeof:mob"],
                    ActivationType::new(24, 20, 30, false, false),
                ),
            ],
        }
    }
}

/// The `typeof:` classes an entity matcher may name (ServerCore's `EntityTypeTests`).
pub const TYPEOF_CLASSES: [&str; 9] = [
    "mob",
    "monster",
    "raider",
    "neutral",
    "ambient",
    "animal",
    "water_animal",
    "villager",
    "projectile",
];

/// An entity matcher, parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Matcher {
    /// `typeof:<class>`.
    Class(&'static str),
    /// `namespace:path`, exactly.
    Id(String),
    /// `namespace:prefix*`: every type of the namespace whose path starts with the prefix.
    Prefix { namespace: String, prefix: String },
}

impl Matcher {
    /// Whether the type `id` (`namespace:path`) of an entity in the classes `is_class` answers for
    /// matches.
    pub fn matches(&self, id: &str, is_class: impl Fn(&str) -> bool) -> bool {
        match self {
            Matcher::Class(class) => is_class(class),
            Matcher::Id(want) => id == want,
            Matcher::Prefix { namespace, prefix } => {
                let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
                ns == namespace && path.starts_with(prefix.as_str())
            }
        }
    }
}

/// Parses one matcher: `typeof:<class>`, a type id (`minecraft:zombie`, or `zombie` for the
/// `minecraft` namespace), or a type id ending in `*` (`mod:*`, `minecraft:pig*`).
pub fn parse_matcher(text: &str) -> Result<Matcher, String> {
    if let Some(class) = text.strip_prefix("typeof:") {
        return TYPEOF_CLASSES
            .iter()
            .find(|c| **c == class)
            .map(|c| Matcher::Class(c))
            .ok_or_else(|| format!("unknown typeof class matcher: {text}"));
    }
    if text.is_empty() {
        return Err("an entity matcher must not be empty".to_owned());
    }
    let (body, wildcard) = match text.strip_suffix('*') {
        Some(body) => (body, true),
        None => (text, false),
    };
    let (namespace, path) = body.split_once(':').unwrap_or(("minecraft", body));
    let valid = |s: &str, extra: &[char]| {
        s.chars().all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || matches!(c, '_' | '-' | '.')
                || extra.contains(&c)
        })
    };
    if namespace.is_empty() || !valid(namespace, &[]) || !valid(path, &['/']) {
        return Err(format!("{text}: not an entity type id"));
    }
    if wildcard {
        Ok(Matcher::Prefix {
            namespace: namespace.to_owned(),
            prefix: path.to_owned(),
        })
    } else if path.is_empty() {
        Err(format!("{text}: the identifier path must not be empty"))
    } else {
        Ok(Matcher::Id(format!("{namespace}:{path}")))
    }
}

impl ServerCore {
    /// Whether every key is still at its default, so a file without the section is written without
    /// it.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The section's own rules, with the key named in the error.
    pub fn check(&self) -> Result<(), String> {
        for (key, radius) in [
            ("item_merge_radius", self.item_merge_radius),
            ("xp_merge_radius", self.xp_merge_radius),
        ] {
            if !radius.is_finite() || radius > 16.0 {
                return Err(format!(
                    "server_core_optimize.{key}: {radius} is not a radius of at most 16 blocks (negative: vanilla's)"
                ));
            }
        }
        if self.xp_merge_fraction == 0 {
            return Err("server_core_optimize.xp_merge_fraction must be 1 or more".to_owned());
        }
        let dynamic = &self.dynamic;
        if dynamic.target_mspt < 2 {
            return Err("server_core_optimize.dynamic.target_mspt must be 2 or more".to_owned());
        }
        for setting in Setting::ALL {
            let (lo, hi) = setting.bounds();
            if let Some(v) = dynamic.default_values.get(setting)
                && !(lo..=hi).contains(&v)
            {
                return Err(format!(
                    "server_core_optimize.dynamic.default_values.{}: {v} is not within {lo} to {hi}",
                    serde_name(setting)
                ));
            }
        }
        for (i, entry) in dynamic.settings.iter().enumerate() {
            let at = format!(
                "server_core_optimize.dynamic.settings[{i}] ({})",
                serde_name(entry.setting)
            );
            if entry.min > entry.max {
                return Err(format!(
                    "{at}: min {} is above max {}",
                    entry.min, entry.max
                ));
            }
            if entry.increment == 0 {
                return Err(format!("{at}: increment must be 1 or more"));
            }
            let (lo, hi) = entry.setting.bounds();
            if entry.bounded_min() > entry.bounded_max() {
                return Err(format!("{at}: min and max are outside {lo} to {hi}"));
            }
        }
        let range = &self.activation_range;
        for (i, matcher) in range.excluded_entity_types.iter().enumerate() {
            parse_matcher(matcher).map_err(|e| {
                format!("server_core_optimize.activation_range.excluded_entity_types[{i}]: {e}")
            })?;
        }
        if range.villager_work_immunity_for < 0 {
            return Err(
                "server_core_optimize.activation_range.villager_work_immunity_for must not be negative"
                    .to_owned(),
            );
        }
        for (i, custom) in range.custom_activation_types.iter().enumerate() {
            let at = format!(
                "server_core_optimize.activation_range.custom_activation_types[{i}] ({})",
                custom.name
            );
            if custom.entity_matcher.is_empty() {
                return Err(format!("{at}: entity_matcher needs at least one matcher"));
            }
            for matcher in &custom.entity_matcher {
                parse_matcher(matcher).map_err(|e| format!("{at}: {e}"))?;
            }
        }
        Ok(())
    }

    /// The section as read, checked; the defaults when the file has none.
    pub fn checked(section: Option<Self>) -> Result<Self, String> {
        let settings = section.unwrap_or_default();
        settings.check()?;
        Ok(settings)
    }
}

/// The key a setting is written under.
pub fn serde_name(setting: Setting) -> &'static str {
    match setting {
        Setting::MobcapPercentage => "mobcap_percentage",
        Setting::ChunkTickDistance => "chunk_tick_distance",
        Setting::SimulationDistance => "simulation_distance",
        Setting::ViewDistance => "view_distance",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<ServerCore, String> {
        let mut table = toml::from_str::<toml::Table>(text).map_err(|e| e.to_string())?;
        let section = table
            .remove("server_core_optimize")
            .map(|s| s.try_into::<ServerCore>().map_err(|e| e.to_string()))
            .transpose()?;
        ServerCore::checked(section)
    }

    #[test]
    fn a_file_without_the_section_is_on() {
        let settings = parse("").unwrap();
        assert!(settings.enable);
        assert!(settings.is_default());
        let off = parse("[server_core_optimize]\nenable = false\n").unwrap();
        assert!(!off.enable && !off.is_default());
    }

    #[test]
    fn the_default_is_servercores_optimized_profile() {
        let settings = parse("").unwrap();
        assert!(settings.enable);
        assert_eq!(settings.item_merge_radius, 2.0);
        assert_eq!(settings.xp_merge_radius, 3.0);
        assert_eq!(settings.xp_merge_fraction, 8);
        assert!(settings.prevent_moving_into_unloaded_chunks);
        assert!(settings.dynamic.enabled);
        assert_eq!(settings.dynamic.settings.len(), 7);
        assert!(settings.activation_range.enabled);
        assert!(settings.activation_range.use_vertical_range);
        let water = &settings.activation_range.custom_activation_types[1];
        assert_eq!((water.name.as_str(), water.activation_range), ("water", 24));
    }

    #[test]
    fn servercores_own_spellings_are_read() {
        let settings = parse(
            "[server_core_optimize]\nenable = true\n[server_core_optimize.dynamic]\n\
             default_values = { CHUNK_TICK_DISTANCE = 4 }\n\
             settings = [{ setting = \"VIEW_DISTANCE\", max = 12, min = 4, increment = 2, interval = 30 }]\n",
        )
        .unwrap();
        assert_eq!(settings.dynamic.default_values.chunk_tick_distance, Some(4));
        // A key left out takes the section's default, as `#[serde(default)]` fills it.
        assert_eq!(settings.dynamic.default_values.mobcap_percentage, Some(100));
        assert_eq!(settings.dynamic.settings[0].setting, Setting::ViewDistance);
    }

    #[test]
    fn a_custom_type_reads_flat() {
        let settings = parse(
            "[server_core_optimize.activation_range]\ncustom_activation_types = [\
             { name = \"cows\", entity_matcher = [\"cow\", \"mod:*\"], activation_range = 8, tick_interval = 10, \
             wakeup_interval = -1, extra_height_up = false, extra_height_down = true }]\n",
        )
        .unwrap();
        let cows = &settings.activation_range.custom_activation_types[0];
        assert_eq!(cows.activation().activation_range, 8);
        assert!(cows.activation().extra_height_down);
    }

    #[test]
    fn bad_values_name_their_key() {
        for (text, key) in [
            (
                "[server_core_optimize]\nxp_merge_fraction = 0\n",
                "xp_merge_fraction",
            ),
            (
                "[server_core_optimize]\nitem_merge_radius = 100.0\n",
                "item_merge_radius",
            ),
            (
                "[server_core_optimize.dynamic]\ntarget_mspt = 1\n",
                "target_mspt",
            ),
            (
                "[server_core_optimize.dynamic]\nsettings = [{ setting = \"view_distance\", max = 4, min = 8, increment = 1, interval = 5 }]\n",
                "settings[0]",
            ),
            (
                "[server_core_optimize.activation_range]\nexcluded_entity_types = [\"typeof:boat\"]\n",
                "excluded_entity_types[0]",
            ),
        ] {
            let err = parse(text).unwrap_err();
            assert!(err.contains(key), "{text}: {err}");
        }
        assert!(parse("[server_core_optimize]\nunknown = 1\n").is_err());
    }

    #[test]
    fn matchers_parse_as_servercore_reads_them() {
        assert_eq!(
            parse_matcher("zombie").unwrap(),
            Matcher::Id("minecraft:zombie".into())
        );
        assert_eq!(
            parse_matcher("typeof:monster").unwrap(),
            Matcher::Class("monster")
        );
        let pig = parse_matcher("minecraft:pig*").unwrap();
        assert!(pig.matches("minecraft:piglin_brute", |_| false));
        assert!(!pig.matches("minecraft:cow", |_| false));
        let any = parse_matcher("mymod:*").unwrap();
        assert!(any.matches("mymod:boss", |_| false));
        assert!(!any.matches("minecraft:boss", |_| false));
        assert!(parse_matcher("minecraft:").is_err());
        assert!(parse_matcher("Bad:Name").is_err());
        assert!(parse_matcher("").is_err());
    }
}
