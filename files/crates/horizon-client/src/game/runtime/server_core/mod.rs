//! ServerCore's optimizations (github.com/Wesley1808/ServerCore), built into the dedicated server
//! (easy-horizon). `server.toml`'s `[server_core_optimize]` turns them on; it is off by default, and
//! once on, every other key starts at ServerCore's optimized profile (`horizon_server_files::server_core`).
//!
//! - Merging: the item and orb merge reach and the orbs' merge fraction (`horizon_core::server_core`,
//!   read by `item_merge.rs` and `item_entities.rs`).
//! - Moves into unloaded chunks: refused in the player and vehicle move handlers (`hub.rs`,
//!   `lan_vehicles.rs`).
//! - Chunk-tick distance and mob cap percentage: read by natural spawning.
//! - Dynamic settings: [`Game::server_core_tick`], after every server tick, follows the tick time
//!   and steps the chunk-tick distance, mob cap percentage, simulation and view distance.
//! - Entity activation range: `horizon_client::mobs::server_core_activation`, which the mob pass
//!   asks through [`Game::server_core_inactive`].
//!
//! What is the same as ServerCore and what is not is written down in `docs/easy-servercore.md`.
use super::Game;
use horizon_client::fast_hash::FxHashSet;
use horizon_client::mobs::server_core_activation as activation;
use horizon_server_files::server_core::{DynamicEntry, ServerCore, Setting};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

/// The settings in force, replaced whole on a change.
static SETTINGS: RwLock<Option<Arc<ServerCore>>> = RwLock::new(None);

/// The settings in force (the defaults, off, until `server.toml` was read).
pub(in crate::game) fn settings() -> Arc<ServerCore> {
    SETTINGS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

/// The dynamic settings' state: ServerCore's `DynamicManager` and the values of its
/// `DynamicSetting`s.
struct DynamicState {
    /// `MinecraftServer.smoothedTickTimeMillis`, fed after every tick.
    smoothed_ms: f64,
    /// `DynamicManager.averageTickTime`: the smoothed time, sampled once a second.
    average_ms: f64,
    /// `DynamicManager.count`: the seconds sampled.
    count: u64,
    /// The server ticks seen, which pace the samples.
    ticks: u64,
    /// The setting values in force, by [`Setting::ALL`] order.
    values: [u32; 4],
    /// Whether [`init`] ran for the settings in force.
    initialized: bool,
}

static DYNAMIC: Mutex<DynamicState> = Mutex::new(DynamicState {
    smoothed_ms: 0.0,
    average_ms: 0.0,
    count: 0,
    ticks: 0,
    values: [100, 10, 10, 10],
    initialized: false,
});

fn slot(setting: Setting) -> usize {
    Setting::ALL
        .iter()
        .position(|s| *s == setting)
        .expect("every setting is in ALL")
}

fn install(settings: ServerCore) {
    use horizon_core::server_core as core;
    if settings.enable {
        core::set_merging(
            settings.item_merge_radius,
            settings.xp_merge_radius,
            settings.xp_merge_fraction,
        );
        core::set_prevent_moving_into_unloaded_chunks(settings.prevent_moving_into_unloaded_chunks);
        activation::install(
            settings
                .activation_range
                .enabled
                .then(|| activation::Settings::from_config(&settings.activation_range)),
        );
    } else {
        core::set_merging(-1.0, -1.0, core::VANILLA_XP_MERGE_FRACTION);
        core::set_prevent_moving_into_unloaded_chunks(false);
        activation::install(None);
    }
    // Back to the values every setting has without ServerCore; `init` sets the configured ones at
    // the next tick.
    core::set_chunk_tick_distance(Setting::ChunkTickDistance.default_value());
    core::set_mobcap_percentage(Setting::MobcapPercentage.default_value());
    {
        let mut dynamic = DYNAMIC.lock().unwrap_or_else(PoisonError::into_inner);
        dynamic.initialized = false;
        dynamic.count = 0;
    }
    *SETTINGS.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(settings));
}

/// The dedicated server's start: reads `[server_core_optimize]` from `server.toml` in the server
/// folder. A section that doesn't parse keeps everything off and says why; the supervisor has
/// already refused to start a game with such a file, so this only covers a game started by hand.
pub(in crate::game) fn load_from_server_toml() {
    match read_server_toml() {
        Ok(settings) => {
            describe(&settings);
            install(settings);
        }
        Err(e) => {
            log::warn!(
                "ServerCore: server.toml [server_core_optimize] is not valid, it stays off: {e}"
            );
            install(ServerCore {
                enable: false,
                ..ServerCore::default()
            });
        }
    }
}

fn read_server_toml() -> Result<ServerCore, String> {
    let text = match std::fs::read_to_string("server.toml") {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    parse(&text)
}

/// The `[server_core_optimize]` section of a whole `server.toml`, checked; the defaults when it
/// has none.
fn parse(text: &str) -> Result<ServerCore, String> {
    let mut table = toml::from_str::<toml::Table>(text).map_err(|e| e.to_string())?;
    let section = table
        .remove("server_core_optimize")
        .map(|s| {
            s.try_into::<ServerCore>()
                .map_err(|e| format!("[server_core_optimize]: {e}"))
        })
        .transpose()?;
    ServerCore::checked(section)
}

fn describe(settings: &ServerCore) {
    if !settings.enable {
        return;
    }
    let mut on = Vec::new();
    if settings.dynamic.enabled {
        on.push(format!(
            "dynamic settings (target {} ms a tick)",
            settings.dynamic.target_mspt
        ));
    }
    if settings.activation_range.enabled {
        on.push("entity activation range".to_owned());
    }
    if settings.prevent_moving_into_unloaded_chunks {
        on.push("no moves into unloaded chunks".to_owned());
    }
    on.push(format!(
        "item merge radius {}, orb merge radius {}, orb merge 1 in {}",
        settings.item_merge_radius, settings.xp_merge_radius, settings.xp_merge_fraction
    ));
    log::info!(
        "ServerCore: on, with {} (server.toml [server_core_optimize])",
        on.join(", ")
    );
}

/// `[entities.spawn_limits]` (or a mod's) under the mob cap percentage in force.
pub(in crate::game) fn scaled_limits(limits: mod_api::SpawnLimits) -> mod_api::SpawnLimits {
    let s = horizon_core::server_core::scaled_mobcap;
    mod_api::SpawnLimits {
        monster: s(limits.monster),
        creature: s(limits.creature),
        ambient: s(limits.ambient),
        axolotls: s(limits.axolotls),
        underground_water_creature: s(limits.underground_water_creature),
        water_creature: s(limits.water_creature),
        water_ambient: s(limits.water_ambient),
    }
}

/// One step of the list, with the settings' values read through `values`: ServerCore's
/// `LinkedSetting.modify` for the entry at `at`. Returns the new value when it moves.
fn step(entries: &[DynamicEntry], at: usize, increase: bool, values: &[u32; 4]) -> Option<u32> {
    let entry = &entries[at];
    let current = values[slot(entry.setting)];
    let (min, max) = (entry.bounded_min(), entry.bounded_max());
    let at_min = |e: &DynamicEntry| values[slot(e.setting)] <= e.bounded_min();
    let at_max = |e: &DynamicEntry| values[slot(e.setting)] >= e.bounded_max();
    let new = if increase {
        current.saturating_add(entry.increment).min(max)
    } else {
        current.saturating_sub(entry.increment).max(min)
    };
    if new == current {
        return None;
    }
    let ok = if new > current {
        !at_max(entry) && entries.get(at + 1).is_none_or(at_max)
    } else {
        !at_min(entry) && (at == 0 || at_min(&entries[at - 1]))
    };
    ok.then_some(new)
}

/// ServerCore's `DynamicManager.runPerformanceChecks`: above `target + 5` ms the first entry that
/// may go down does; below `max(target - 5, 2)` ms the last that may go up does. One change at
/// most, and only by an entry whose `interval` divides the seconds counted.
fn check(
    entries: &[DynamicEntry],
    target: u32,
    average_ms: f64,
    count: u64,
    values: &[u32; 4],
) -> Option<(Setting, u32)> {
    let target = f64::from(target);
    let decrease = average_ms > target + 5.0;
    let increase = average_ms < (target - 5.0).max(2.0);
    if !decrease && !increase {
        return None;
    }
    let mut order: Vec<usize> = (0..entries.len()).collect();
    if increase {
        order.reverse();
    }
    order.into_iter().find_map(|at| {
        let entry = &entries[at];
        let due = entry.interval > 0 && count.is_multiple_of(u64::from(entry.interval));
        due.then(|| step(entries, at, increase, values))
            .flatten()
            .map(|new| (entry.setting, new))
    })
}

/// The starting values (ServerCore's `initDefaultValues` and `recalculateValues`): a value in
/// `default_values`, held to the setting's bounds; else the highest `max` the list gives it; else,
/// for view and simulation distance, what the server runs with; else the setting's default.
fn start_values(settings: &ServerCore, view: u32, simulation: u32) -> ([u32; 4], [bool; 4]) {
    let mut values = [0; 4];
    let mut apply = [false; 4];
    for setting in Setting::ALL {
        let (lo, hi) = setting.bounds();
        let i = slot(setting);
        if let Some(v) = settings.dynamic.default_values.get(setting) {
            values[i] = v.clamp(lo, hi);
            apply[i] = true;
            continue;
        }
        let listed = settings
            .dynamic
            .settings
            .iter()
            .filter(|e| e.setting == setting)
            .map(DynamicEntry::bounded_max)
            .max();
        values[i] = match setting {
            Setting::ViewDistance => view,
            Setting::SimulationDistance => simulation,
            _ => listed.unwrap_or_else(|| setting.default_value()),
        };
        // ServerCore always applies the two it owns, the chunk-tick distance and the mob cap
        // percentage; view and simulation distance only when `default_values` names them.
        apply[i] = matches!(
            setting,
            Setting::ChunkTickDistance | Setting::MobcapPercentage
        );
    }
    (values, apply)
}

impl Game<'_> {
    /// The server's view and simulation distance in force.
    fn server_core_distances(&self) -> (u32, u32) {
        self.lan.as_ref().map_or(
            (
                self.settings.render_distance.max(0) as u32,
                self.settings.simulation_distance.max(0) as u32,
            ),
            |host| {
                (
                    host.hub.config.view_distance.max(0) as u32,
                    host.hub.config.simulation_distance.max(0) as u32,
                )
            },
        )
    }

    /// Puts one dynamic setting's value in force.
    fn server_core_apply(&mut self, setting: Setting, value: u32) {
        match setting {
            Setting::MobcapPercentage => horizon_core::server_core::set_mobcap_percentage(value),
            Setting::ChunkTickDistance => horizon_core::server_core::set_chunk_tick_distance(value),
            // As the management protocol's `serversettings/view_distance/set` and
            // `simulation_distance/set` do (`PlayerList.setViewDistance`, `setSimulationDistance`),
            // without writing `server.properties`.
            Setting::ViewDistance => {
                let distance = value as i32;
                self.set_view_distance(distance);
                self.settings.render_distance = distance;
            }
            Setting::SimulationDistance => {
                let distance = value as i32;
                self.set_simulation_distance(distance);
                self.settings.simulation_distance = distance;
            }
        }
    }

    /// After every server tick: the dynamic settings follow the tick time (ServerCore's
    /// `DynamicManager.update`), and the activation range forgets mobs long gone.
    pub(in crate::game) fn server_core_tick(&mut self, took: Duration) {
        let settings = settings();
        let mut changes: Vec<(Setting, u32)> = Vec::new();
        let ticks;
        {
            let (view, simulation) = self.server_core_distances();
            let mut d = DYNAMIC.lock().unwrap_or_else(PoisonError::into_inner);
            d.ticks = d.ticks.wrapping_add(1);
            ticks = d.ticks;
            // `smoothedTickTimeMillis * 0.8F + tickMillis * 0.19999999F`.
            let ms = took.as_secs_f64() * 1000.0;
            d.smoothed_ms = d.smoothed_ms * 0.8 + ms * 0.199_999_99;
            if settings.enable && !d.initialized {
                let (values, apply) = start_values(&settings, view, simulation);
                d.values = values;
                d.initialized = true;
                for setting in Setting::ALL {
                    if apply[slot(setting)] {
                        changes.push((setting, values[slot(setting)]));
                    }
                }
            }
            if ticks.is_multiple_of(20) {
                d.average_ms = d.smoothed_ms;
                d.count = d.count.wrapping_add(1);
                if settings.enable && settings.dynamic.enabled {
                    // What the server runs with now: a command or the management protocol may have
                    // changed it (ServerCore's `PlayerList` hooks).
                    d.values[slot(Setting::ViewDistance)] = view;
                    d.values[slot(Setting::SimulationDistance)] = simulation;
                    if let Some((setting, new)) = check(
                        &settings.dynamic.settings,
                        settings.dynamic.target_mspt,
                        d.average_ms,
                        d.count,
                        &d.values,
                    ) {
                        let old = d.values[slot(setting)];
                        d.values[slot(setting)] = new;
                        log::info!(
                            "ServerCore: {} {old} -> {new} (average {:.1} ms a tick, target {} ms)",
                            setting.label(),
                            d.average_ms,
                            settings.dynamic.target_mspt
                        );
                        changes.push((setting, new));
                    }
                }
            }
        }
        for (setting, value) in changes {
            self.server_core_apply(setting, value);
        }
        activation::forget_stale(ticks);
    }

    /// The mobs of a mob pass that skip this tick under the activation range (none while it is
    /// off). `hears_tick` says whether a mod hears a type's every tick; such mobs always tick.
    pub(in crate::game) fn server_core_inactive<'m>(
        &self,
        mobs: impl IntoIterator<Item = &'m horizon_client::mobs::Mob>,
        hears_tick: &mut dyn FnMut(&std::sync::Arc<horizon_client::mobs::MobType>) -> bool,
    ) -> FxHashSet<u32> {
        if activation::settings().is_none() {
            return FxHashSet::default();
        }
        let players: Vec<activation::Activator> = self
            .level_players_iter()
            .filter(|p| !p.spectator)
            .map(|p| activation::Activator {
                position: [p.position.x, p.position.y, p.position.z],
                bounds: p.bounds,
            })
            .collect();
        let (view, _) = self.server_core_distances();
        let mobs: Vec<&horizon_client::mobs::Mob> = mobs.into_iter().collect();
        // Asked up front: the closure the pass gets must not borrow `hears_tick` mutably.
        let heard: FxHashSet<u32> = mobs
            .iter()
            .filter(|m| hears_tick(&m.kind))
            .map(|m| m.id)
            .collect();
        let portals = &self.portals.entities;
        let must_tick = |m: &horizon_client::mobs::Mob| {
            heard.contains(&m.id)
                || portals
                    .get(&m.id)
                    .is_some_and(|s| s.cooldown > 0 || s.process.is_some())
                || m.extra
                    .effects
                    .iter()
                    .any(|e| horizon_client_core::potions::is_mod_effect(e.id))
        };
        let cx = activation::PassContext {
            players: &players,
            view_distance: view as i32,
            game_time: self.world.game_time,
            must_tick: &must_tick,
        };
        activation::pass(mobs, &cx)
    }
}

#[cfg(test)]
mod activation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_server_files::server_core::Dynamic;

    fn entries() -> Vec<DynamicEntry> {
        Dynamic::default().settings
    }

    fn values(mobcap: u32, ctd: u32, sim: u32, view: u32) -> [u32; 4] {
        [mobcap, ctd, sim, view]
    }

    #[test]
    fn an_overloaded_server_lowers_the_first_entry_first() {
        let list = entries();
        // Above 40 ms with everything at its max: the chunk-tick distance goes 10 -> 9.
        assert_eq!(
            check(&list, 35, 41.0, 15, &values(100, 10, 10, 10)),
            Some((Setting::ChunkTickDistance, 9))
        );
        // Not on a second the entries' 15-second interval falls on.
        assert_eq!(check(&list, 35, 41.0, 16, &values(100, 10, 10, 10)), None);
        // Within 5 ms of the target nothing moves.
        assert_eq!(check(&list, 35, 39.0, 15, &values(100, 10, 10, 10)), None);
    }

    #[test]
    fn the_next_entry_waits_for_the_one_before_it_to_reach_its_min() {
        let list = entries();
        // The chunk-tick distance is at 6, the first entry's min: the mob cap goes down next.
        assert_eq!(
            check(&list, 35, 60.0, 30, &values(100, 6, 10, 10)),
            Some((Setting::MobcapPercentage, 90))
        );
        // Everything down to the last step: the view distance, every 150 seconds.
        assert_eq!(check(&list, 35, 60.0, 30, &values(30, 2, 2, 10)), None);
        assert_eq!(
            check(&list, 35, 60.0, 150, &values(30, 2, 2, 10)),
            Some((Setting::ViewDistance, 9))
        );
    }

    #[test]
    fn a_server_that_keeps_up_raises_the_last_lowered_first() {
        let list = entries();
        // Below 30 ms, the view distance (last entry) is raised first.
        assert_eq!(
            check(&list, 35, 20.0, 150, &values(30, 2, 2, 5)),
            Some((Setting::ViewDistance, 6))
        );
        // With it at its max, the second simulation distance entry (6..2) comes next.
        assert_eq!(
            check(&list, 35, 20.0, 15, &values(30, 2, 2, 10)),
            Some((Setting::SimulationDistance, 3))
        );
        // Everything at its max: nothing to raise.
        assert_eq!(check(&list, 35, 20.0, 150, &values(100, 10, 10, 10)), None);
    }

    #[test]
    fn the_start_values_follow_servercores_rules() {
        let mut settings = ServerCore {
            enable: true,
            ..ServerCore::default()
        };
        let (values, apply) = start_values(&settings, 12, 8);
        assert_eq!(values, [100, 10, 8, 12]);
        assert_eq!(apply, [true, true, false, false]);
        settings.dynamic.default_values.view_distance = Some(40);
        settings.dynamic.default_values.chunk_tick_distance = None;
        let (values, apply) = start_values(&settings, 12, 8);
        // Held to 32; the chunk-tick distance takes the highest max in the list.
        assert_eq!(values, [100, 10, 8, 32]);
        assert_eq!(apply, [true, true, false, true]);
    }

    #[test]
    fn the_section_parses_from_a_whole_file() {
        let s = parse("[server_core_optimize]\nenable = true\n[tt20]\nenable = true\n").unwrap();
        assert!(s.enable);
        assert!(parse("").unwrap().enable);
        assert!(!parse("[server_core_optimize]\nenable = false\n").unwrap().enable);
        assert!(parse("[server_core_optimize]\nenable = 3\n").is_err());
    }
}
