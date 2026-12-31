//! ServerCore's entity activation range (github.com/Wesley1808/ServerCore, itself from Spigot and
//! Paper), built into the dedicated server (easy-horizon): a mob far from every player skips its
//! tick, apart from a full tick every `tick_interval` ticks, a wake-up every `wakeup_interval`
//! seconds and the immunities that wake it while it does something a player would see stall.
//! `[server_core_optimize.activation_range]` turns it on (`horizon_server_files::server_core`); the
//! game's `server_core` module installs the settings and asks [`pass`] at the start of each mob pass
//! which mobs skip this tick.
//!
//! A skipped mob is treated as vanilla treats a mob past the simulation distance: its despawn check
//! runs, the rest of its tick does not, and nothing about it is saved differently. What runs while it
//! is inactive is [`inactive_tick`]. The state here (when each mob was last activated) is kept by
//! entity id, outside the mob, so it is never saved and a restart starts every mob active.
//!
//! Where this differs from ServerCore, it keeps more mobs ticking, never fewer: a mob that DAB would
//! never slow (`dab::exempt`: a target, anger, a recent hurt, riding or ridden, a lead, a tamed mob
//! that isn't sitting, a raid, the farm and villager tasks it lists), a baby or a mob in love, a
//! mob that burns, dies or is in water or lava, a tadpole and a trap skeleton horse always tick.
//! Only mobs take part: items, experience orbs, projectiles and vehicles always tick.
use super::{Mob, Species};
use crate::fast_hash::{FxHashMap, FxHashSet};
use horizon_core::geometry::Aabb;
use horizon_server_files::server_core::{self as config, Matcher};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// An activation type, as the settings give it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Type {
    pub range: i32,
    pub tick_interval: i32,
    pub wakeup_interval: i32,
    pub up: bool,
    pub down: bool,
}

impl From<config::ActivationType> for Type {
    fn from(t: config::ActivationType) -> Self {
        Self {
            range: t.activation_range,
            tick_interval: t.tick_interval,
            wakeup_interval: t.wakeup_interval,
            up: t.extra_height_up,
            down: t.extra_height_down,
        }
    }
}

/// The settings in force, with every matcher parsed.
#[derive(Clone, Debug)]
pub struct Settings {
    pub tick_new_entities: bool,
    pub use_vertical_range: bool,
    pub villager_tick_panic: bool,
    pub villager_work_immunity_after: i32,
    pub villager_work_immunity_for: i32,
    pub excluded: Vec<Matcher>,
    pub default_type: Type,
    pub custom: Vec<(Vec<Matcher>, Type)>,
}

impl Settings {
    /// The settings of a checked section (`ActivationRange::check` refused bad matchers already; one
    /// that still fails to parse matches nothing).
    pub fn from_config(c: &config::ActivationRange) -> Self {
        let parse = |list: &[String]| -> Vec<Matcher> {
            list.iter()
                .filter_map(|m| config::parse_matcher(m).ok())
                .collect()
        };
        Self {
            tick_new_entities: c.tick_new_entities,
            use_vertical_range: c.use_vertical_range,
            villager_tick_panic: c.villager_tick_panic,
            villager_work_immunity_after: c.villager_work_immunity_after,
            villager_work_immunity_for: c.villager_work_immunity_for,
            excluded: parse(&c.excluded_entity_types),
            default_type: c.default_activation_type.into(),
            custom: c
                .custom_activation_types
                .iter()
                .map(|t| (parse(&t.entity_matcher), t.activation().into()))
                .collect(),
        }
    }

    /// `ActivationRange.activateEntities`' reach: the largest custom type's range.
    fn max_custom_range(&self) -> i32 {
        self.custom
            .iter()
            .map(|(_, t)| t.range)
            .max()
            .unwrap_or(i32::MIN)
    }
}

static SETTINGS: RwLock<Option<Arc<Settings>>> = RwLock::new(None);

/// Installs the settings (`None`: activation range off, every mob ticks). Every mob starts active
/// again, as after a restart.
pub fn install(settings: Option<Settings>) {
    *SETTINGS.write().unwrap_or_else(PoisonError::into_inner) = settings.map(Arc::new);
    states().clear();
}

/// The settings in force, if activation range is on.
pub fn settings() -> Option<Arc<Settings>> {
    SETTINGS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// One mob's activation, relative to the current tick: ServerCore keeps `activatedTick` and
/// `activatedImmunityTick` as server ticks; here they are kept as ticks from now, counted down by
/// each pass of the mob, so a region that ticks on its own schedule counts its own mobs' ticks.
#[derive(Clone, Debug)]
struct State {
    /// `activatedTick - currentTick`: active while 0 or more.
    active: i64,
    /// `activatedImmunityTick - currentTick`.
    immune: i64,
    /// The type it was resolved for, so a new mob that reuses an id is resolved again.
    kind: Arc<str>,
    /// Its activation type: an index into the custom types, or `None` for the default type.
    custom: Option<usize>,
    /// `servercore$excluded`: it always ticks.
    excluded: bool,
    /// The [`EPOCH`] of its last pass, for [`forget_stale`].
    seen: u32,
}

static STATES: Mutex<Option<FxHashMap<u32, State>>> = Mutex::new(None);
/// Counts up once every [`STALE_TICKS`] server ticks; a mob unseen for two epochs is forgotten.
static EPOCH: AtomicU32 = AtomicU32::new(0);
const STALE_TICKS: u64 = 1200;

struct States(std::sync::MutexGuard<'static, Option<FxHashMap<u32, State>>>);
impl States {
    fn map(&mut self) -> &mut FxHashMap<u32, State> {
        self.0.get_or_insert_with(FxHashMap::default)
    }
    fn clear(&mut self) {
        *self.0 = None;
    }
}
fn states() -> States {
    States(STATES.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Called by the server thread after every server tick: once every minute, forgets the mobs no pass
/// has seen for a minute or more (removed, unloaded, gone to another level).
pub fn forget_stale(server_tick: u64) {
    if server_tick == 0 || !server_tick.is_multiple_of(STALE_TICKS) {
        return;
    }
    let epoch = EPOCH.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if let Some(map) = states().0.as_mut() {
        map.retain(|_, s| epoch.wrapping_sub(s.seen) < 2);
    }
}

/// A player that activates mobs: a non-spectator in the level.
#[derive(Clone, Copy, Debug)]
pub struct Activator {
    pub position: [f64; 3],
    pub bounds: Aabb,
}

/// What a mob pass gives [`pass`] besides the mobs.
pub struct PassContext<'a> {
    /// The level's non-spectator players.
    pub players: &'a [Activator],
    /// The server's view distance, which caps the reach (`(viewDistance << 4) - 8`).
    pub view_distance: i32,
    /// The level's game time (a piston's push is dated by it).
    pub game_time: i64,
    /// Whether the game knows a reason this mob must tick this tick (a portal, a mod that hears its
    /// tick, a mod effect on it).
    pub must_tick: &'a dyn Fn(&Mob) -> bool,
}

/// The vanilla class tests ServerCore's `typeof:` matchers name, for a mob.
pub fn is_class(m: &Mob, class: &str) -> bool {
    let s = m.species();
    let category = m.kind.category.as_str();
    match class {
        // Every entity in the mob list is a `Mob` but the mannequin (an `Avatar`).
        "mob" => s != Species::Mannequin,
        "monster" => m.is_enemy(),
        "raider" => super::raider::is_raider(s),
        "neutral" => matches!(
            s,
            Species::Wolf
                | Species::Bee
                | Species::PolarBear
                | Species::IronGolem
                | Species::Enderman
                | Species::ZombifiedPiglin
        ),
        "ambient" => category == "ambient",
        // `AgeableMob`: the animals, which spawn as creatures (but the allay and the tadpole, which
        // are not ageable), the villagers and the hoglin, the one animal that is an enemy.
        "animal" => {
            matches!(
                s,
                Species::Villager | Species::WanderingTrader | Species::Hoglin
            ) || (category == "creature" && !matches!(s, Species::Allay | Species::Tadpole))
                || matches!(
                    s,
                    Species::Axolotl
                        | Species::ZombieHorse
                        | Species::SkeletonHorse
                        | Species::CamelHusk
                )
        }
        // `WaterAnimal`: squids, the dolphin and the fish (the tadpole among them).
        "water_animal" => matches!(
            s,
            Species::Squid
                | Species::GlowSquid
                | Species::Dolphin
                | Species::Cod
                | Species::Salmon
                | Species::TropicalFish
                | Species::Pufferfish
                | Species::Tadpole
        ),
        "villager" => matches!(s, Species::Villager | Species::WanderingTrader),
        // No mob is a projectile.
        _ => false,
    }
}

fn matches(m: &Mob, matcher: &Matcher) -> bool {
    matcher.matches(&m.kind.id, |class| is_class(m, class))
}

/// `ActivationRange.initializeEntityActivationType`: the first custom type with a matcher that
/// matches, else the default type.
fn resolve_type(m: &Mob, s: &Settings) -> Option<usize> {
    s.custom
        .iter()
        .position(|(matchers, _)| matchers.iter().any(|x| matches(m, x)))
}

fn type_of(s: &Settings, custom: Option<usize>) -> Type {
    custom.map_or(s.default_type, |i| s.custom[i].1)
}

/// `ActivationRange.isExcluded`, for the mobs: a type that never goes inactive, a mob that never
/// does (the wither; the mannequin, a player's stand-in) or one the settings exclude.
fn is_excluded(m: &Mob, s: &Settings, t: Type) -> bool {
    t.tick_interval == 0
        || t.tick_interval == 1
        || t.range <= 0
        || matches!(m.species(), Species::Wither | Species::Mannequin)
        || s.excluded.iter().any(|x| matches(m, x))
}

/// `ActivationRange.isWithinRange` for one player, after `activateEntities`' box around the player
/// (`inflate(maxRange, 256, maxRange)`).
fn within_range(m: &Mob, p: &Activator, t: Type, s: &Settings, reach: i32) -> bool {
    let reach = f64::from(reach);
    let around = Aabb::new(
        horizon_core::geometry::Vec3::new(
            p.bounds.min_position().x - reach,
            p.bounds.min_position().y - 256.0,
            p.bounds.min_position().z - reach,
        ),
        horizon_core::geometry::Vec3::new(
            p.bounds.max_position().x + reach,
            p.bounds.max_position().y + 256.0,
            p.bounds.max_position().z + reach,
        ),
    );
    if !m.bounds().intersects(around) {
        return false;
    }
    let block = |v: f64| v.floor() as i64;
    let (px, py, pz) = (
        block(p.position[0]),
        block(p.position[1]),
        block(p.position[2]),
    );
    let (ex, ey, ez) = (
        block(m.position.x),
        block(m.position.y),
        block(m.position.z),
    );
    let range = i64::from(t.range);
    if (px - ex).abs().max((pz - ez).abs()) > range {
        return false;
    }
    if s.use_vertical_range {
        let dy = ey - py;
        return (-range..=range).contains(&dy) || (dy > 0 && t.up) || (dy < 0 && t.down);
    }
    true
}

/// `ActivationRange.shouldTick` with this server's own additions: whether the mob ticks this tick
/// whatever its distance.
fn should_tick(
    m: &Mob,
    excluded: bool,
    custom: Option<usize>,
    s: &Settings,
    cx: &PassContext,
) -> bool {
    excluded
        || (m.age < 200 && (custom.is_none() || s.tick_new_entities))
        || m.hurt_time > 0
        || m.extra.leash_player.is_some()
        || (cx.must_tick)(m)
        // This server's: what DAB never slows, and what a skipped tick would freeze in a way a
        // player could see or a farm would depend on.
        || super::dab::exempt(m)
        || m.health <= 0.0
        || m.death_time > 0
        || m.fire_ticks > 0
        || m.fluids.in_water
        || m.fluids.in_lava
        || m.is_baby()
        || m.extra.in_love > 0
        || m.species() == Species::Tadpole
        || (m.species() == Species::SkeletonHorse && m.extra.trap)
}

const PANIC_ACTIVITIES: [super::villager_brain::Act; 4] = [
    super::villager_brain::Act::Hide,
    super::villager_brain::Act::PreRaid,
    super::villager_brain::Act::Raid,
    super::villager_brain::Act::Panic,
];

fn villager_active(m: &Mob, act: super::villager_brain::Act) -> bool {
    super::villager::ext(m)
        .and_then(|e| e.brain.as_deref())
        .is_some_and(|b| b.is_active(act))
}

/// `ActivationRange.checkEntityImmunities`: the ticks an inactive mob wakes up for, or -1.
fn immunity(m: &Mob, state: &State, t: Type, s: &Settings) -> i64 {
    let since = -state.active;
    if t.wakeup_interval > 0 && since >= i64::from(t.wakeup_interval) * 20 {
        return 100;
    }
    if m.fire_ticks > 0 {
        return 2;
    }
    if state.immune >= 0 {
        return 1;
    }
    if m.health <= 0.0 {
        return 40;
    }
    if m.fluids.in_water {
        return 100;
    }
    if !m.on_ground
        && !m.fluids.in_water
        && !matches!(
            m.species(),
            Species::Phantom | Species::Bat | Species::Ghast | Species::HappyGhast
        )
    {
        return 100;
    }
    if m.ai.jumping || !m.extra.effects.is_empty() || m.on_climbable {
        return 1;
    }
    if m.ai.target.is_some() {
        return 20;
    }
    if m.species() == Species::Villager {
        if s.villager_tick_panic && PANIC_ACTIVITIES.into_iter().any(|a| villager_active(m, a)) {
            return 100;
        }
        let after = s.villager_work_immunity_after;
        if after > 0
            && since >= i64::from(after)
            && villager_active(m, super::villager_brain::Act::Work)
        {
            return i64::from(s.villager_work_immunity_for);
        }
    }
    if matches!(m.species(), Species::Llama | Species::TraderLlama) && m.extra.leader.is_some() {
        return 1;
    }
    if m.is_baby() || m.extra.in_love > 0 {
        return 5;
    }
    if m.species() == Species::Sheep && m.extra.sheared {
        return 1;
    }
    if m.species() == Species::Creeper && m.swell > 0 {
        return 20;
    }
    if !m.ai.targets.running_names().is_empty() {
        return 0;
    }
    -1
}

/// Decides, at the start of a mob pass, which of `mobs` skip their tick: the ids returned. Each mob
/// counts one tick down; call it once a pass. With activation range off it returns nothing and
/// touches nothing.
pub fn pass<'m>(mobs: impl IntoIterator<Item = &'m Mob>, cx: &PassContext) -> FxHashSet<u32> {
    let mut inactive = FxHashSet::default();
    let Some(s) = settings() else {
        return inactive;
    };
    let reach = s
        .max_custom_range()
        .min(cx.view_distance.saturating_mul(16).saturating_sub(8));
    let epoch = EPOCH.load(Ordering::Relaxed);
    let mut guard = states();
    let map = guard.map();
    for m in mobs {
        if m.removed {
            continue;
        }
        let state = match map.entry(m.id) {
            std::collections::hash_map::Entry::Occupied(e) if *e.get().kind == *m.kind.id => {
                let state = e.into_mut();
                state.active = state.active.saturating_sub(1);
                state.immune = state.immune.saturating_sub(1);
                state
            }
            entry => {
                let custom = resolve_type(m, &s);
                let excluded = is_excluded(m, &s, type_of(&s, custom));
                let fresh = State {
                    active: -1,
                    immune: -1,
                    kind: Arc::from(m.kind.id.as_str()),
                    custom,
                    excluded,
                    seen: epoch,
                };
                match entry {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        e.insert(fresh);
                        e.into_mut()
                    }
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(fresh),
                }
            }
        };
        state.seen = epoch;
        let t = type_of(&s, state.custom);
        // A moving block pushed it lately: it ticks for a second (ServerCore's piston hooks).
        let piston = m.piston.game_time >= cx.game_time.saturating_sub(1)
            && m.piston.deltas.iter().any(|d| *d != 0.0);
        if piston {
            state.active = state.active.max(20);
            state.immune = state.immune.max(20);
        }
        // `activateEntities` / `activateEntity`.
        if state.active < 0
            && (state.excluded || cx.players.iter().any(|p| within_range(m, p, t, &s, reach)))
        {
            state.active = 19;
        }
        // `checkIfActive`.
        if should_tick(m, state.excluded, state.custom, &s, cx) {
            state.active = 0;
            continue;
        }
        if state.active >= 0 {
            continue;
        }
        let inactive_ticks = -state.active - 1;
        if inactive_ticks % 20 == 0 {
            let immunity = immunity(m, state, t, &s);
            if immunity >= 0 {
                state.active = immunity;
                continue;
            }
        }
        if t.tick_interval > 0 && inactive_ticks % i64::from(t.tick_interval) == 0 {
            continue;
        }
        inactive.insert(m.id);
    }
    inactive
}

/// What an inactive mob still does in a tick it skips (ServerCore's `inactiveTick`): its idle time
/// grows (vanilla's random despawn reads it), an adult's breeding pause counts down, and a chicken's
/// egg timer counts down to its last tick, so the egg comes at its next full tick. Its goals, brain,
/// movement and every other timer wait for that full tick.
pub fn inactive_tick(m: &mut Mob) {
    m.ai.no_action_time = m.ai.no_action_time.wrapping_add(1);
    if is_class(m, "animal") && m.extra.age > 0 {
        m.extra.age -= 1;
    }
    if m.species() == Species::Chicken && !m.extra.jockey && m.extra.egg_time > 1 {
        m.extra.egg_time -= 1;
    }
}

#[cfg(test)]
#[path = "server_core_activation_tests.rs"]
mod tests;
