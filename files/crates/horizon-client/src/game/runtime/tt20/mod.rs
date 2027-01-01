//! The tt20 mod (github.com/snackbag/tt20), built into the dedicated server instead of loaded as a
//! mod (easy-horizon). `server.toml`'s `[tt20]` turns it on; it is off by default, and once on,
//! every other key starts at tt20's own default (`horizon_server_files::tt20`).
//!
//! Below 20 TPS, timers counted in ticks are shortened, or the missed ticks are applied on top, so
//! they take about as long in real time as at 20 TPS: digging, eating, bows and crossbows, item
//! cooldowns, the hurt cooldown, effects, pickup delays, portals, sleeping, growing up and breeding,
//! fluids, random ticks, a warden's dig cooldown, a shrieker's shriek, and (off by default) TNT
//! fuses and block entities. Each timer's own code asks `horizon_core::tt20`, which this module
//! feeds: the settings on a change, and the TPS meter after every tick ([`on_tick`]).
//!
//! What is the same as tt20 and what is not is written down in `docs/easy-tt20.md`.
#[cfg(test)]
mod behaviour_tests;
mod commands;

pub(in crate::game) use commands::run as run_command;

use horizon_core::tt20::{self as core, Meter, Part};
use horizon_server_files::tt20::Tt20;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::Instant;

/// The settings in force, replaced whole on a change.
static SETTINGS: RwLock<Option<Arc<Tt20>>> = RwLock::new(None);
/// tt20's `TPS_CALCULATOR`, fed on the server thread after every tick.
static METER: Mutex<Meter> = Mutex::new(Meter::new());
/// The steady clock the meter's milliseconds count from.
static EPOCH: OnceLock<Instant> = OnceLock::new();

/// The settings in force (the defaults until `server.toml` was read).
pub(in crate::game) fn settings() -> Arc<Tt20> {
    SETTINGS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

fn install(settings: Tt20) {
    core::set_active(settings.active_parts());
    core::set_vanilla_lagback(settings.vanilla_lagback);
    core::set_watchdog(settings.server_watchdog);
    *SETTINGS.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(settings));
}

/// The dedicated server's start: reads `[tt20]` from `server.toml` in the server folder. A
/// section that doesn't parse keeps tt20 off and says why; the supervisor has already refused to
/// start a game with such a file, so this only covers a game started by hand.
pub(in crate::game) fn load_from_server_toml() {
    match read_server_toml() {
        Ok(settings) => {
            describe(&settings);
            install(settings);
        }
        Err(e) => {
            log::warn!("tt20: server.toml [tt20] is not valid, tt20 stays off: {e}");
            install(Tt20 {
                enable: false,
                ..Tt20::default()
            });
        }
    }
}

/// After every server tick (paused ones too, so a pause is no long tick to make up for):
/// the meter takes the time, and the next tick reads its TPS and missed ticks.
pub(in crate::game) fn on_tick() {
    let now = EPOCH.get_or_init(Instant::now).elapsed().as_millis();
    let now = u64::try_from(now).unwrap_or(u64::MAX);
    METER.lock().unwrap_or_else(PoisonError::into_inner).tick(now);
}

/// What `/tt20 tps` and `/tt20 status` show: the last tick's TPS, the average, the TPS timers use,
/// the last tick's length in ms and the missed ticks not yet applied.
pub(in crate::game) struct Reading {
    pub tps: f64,
    pub average: f64,
    pub accurate: f64,
    pub mspt: u64,
    pub missed: f64,
}

pub(in crate::game) fn reading() -> Reading {
    let meter = METER.lock().unwrap_or_else(PoisonError::into_inner);
    Reading {
        tps: meter.tps(),
        average: meter.average(),
        accurate: meter.accurate(),
        mspt: meter.mspt(),
        missed: meter.all_missed(),
    }
}

/// How many more times the block entity at `pos` ticks this tick: the missed ticks, when
/// `block_entity_acceleration` is on and its block passes the mask.
pub(in crate::game) fn block_entity_repeats(game: &crate::game::Game<'_>, pos: (i32, i32, i32)) -> u32 {
    let missed = core::missed(Part::BlockEntity);
    if missed == 0 {
        return 0;
    }
    let state = game.world.block(pos.0, pos.1, pos.2);
    match game.pack.assets.registry.state(state) {
        Some(definition) if settings().mask_allows(&definition.name) => missed,
        _ => 0,
    }
}

/// The use time vanilla gives what is held until let go (a bow, a shield, a trident, a spear).
const HELD_USE: i32 = 72_000;

/// tt20's dig speed-up (`block_breaking_acceleration`): a progress below a whole block per tick
/// grows by 20 / TPS, but never to a whole block (that would break it on the first tick).
pub(in crate::game) fn destroy_progress(progress: f32) -> f32 {
    if !(progress < 1.0) || !core::on(Part::BlockBreaking) {
        return progress;
    }
    core::speed(Part::BlockBreaking, progress).min(f32::from_bits(1.0f32.to_bits() - 1))
}

/// tt20's use time (`eating_acceleration`), for every item but bows and crossbows. Unlike tt20, a
/// use held until let go (72000 ticks) keeps its time: the time decides nothing there, and a
/// trident's or a shield's count of the ticks it has been held would jump when the TPS changed
/// during the hold.
pub(in crate::game) fn use_duration(bow_or_crossbow: bool, duration: i32) -> i32 {
    if bow_or_crossbow || duration >= HELD_USE {
        return duration;
    }
    core::ticks(Part::Eating, duration)
}

/// tt20's bow power (`bow_acceleration`): the power at release grows by 20 / TPS. Unlike tt20 it
/// stays at most 1, a full pull: above it tt20's arrows fly faster than a full pull's and are no
/// critical hit.
pub(in crate::game) fn bow_power(power: f32) -> f32 {
    core::speed(Part::Bow, power).min(1.0)
}

fn read_server_toml() -> Result<Tt20, String> {
    let text = match std::fs::read_to_string("server.toml") {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    parse(&text)
}

/// The `[tt20]` section of a whole `server.toml`, checked; the defaults when it has none.
fn parse(text: &str) -> Result<Tt20, String> {
    let mut table = toml::from_str::<toml::Table>(text).map_err(|e| e.to_string())?;
    let section = table
        .remove("tt20")
        .map(|s| s.try_into::<Tt20>().map_err(|e| format!("[tt20]: {e}")))
        .transpose()?;
    Tt20::checked(section)
}

fn describe(settings: &Tt20) {
    if settings.enable {
        let on: Vec<&str> = horizon_server_files::tt20::PARTS
            .iter()
            .filter(|(key, ..)| settings.part(key))
            .map(|(key, ..)| key.trim_end_matches("_acceleration"))
            .collect();
        log::info!("tt20: on, accelerating {} (server.toml [tt20])", on.join(", "));
    }
    if !settings.vanilla_lagback {
        log::info!("tt20: vanilla_lagback = false, a player's too-quick move is dropped, not sent back");
    }
    if !settings.server_watchdog {
        log::warn!("tt20: server_watchdog = false, the watchdog will not stop a hung server");
    }
}

/// `/tt20 reload`: `server.toml` read again. On an error the settings stay as they were.
pub(in crate::game) fn reload() -> Result<(), String> {
    let settings = read_server_toml()?;
    describe(&settings);
    install(settings);
    Ok(())
}

/// A change made by a command: applied now, then written to `server.toml` so it outlives a
/// restart. The new settings apply even when the file can't be written (the error says so).
pub(in crate::game) fn change(edit: impl FnOnce(&mut Tt20)) -> Result<(), String> {
    let mut next = (*settings()).clone();
    edit(&mut next);
    next.check()?;
    let saved = save_section(&next);
    install(next);
    saved
}

/// Rewrites only `server.toml`'s `[tt20]` section (or appends one), keeping every other line as
/// it was. Written to a temporary file first, then renamed over the old one, so a crash mid-write
/// never leaves a cut-off `server.toml`.
fn save_section(settings: &Tt20) -> Result<(), String> {
    let path = std::path::Path::new("server.toml");
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("server.toml: {e}")),
    };
    let out = with_section(&text, settings)?;
    let tmp = path.with_extension("toml.tt20-tmp");
    std::fs::write(&tmp, out).map_err(|e| format!("server.toml: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("server.toml: {e}")
    })
}

/// `text` with its `[tt20]` section replaced by `settings`, checked to read back the same.
fn with_section(text: &str, settings: &Tt20) -> Result<String, String> {
    let mut only = toml::Table::new();
    only.insert(
        "tt20".into(),
        toml::Value::try_from(settings).map_err(|e| e.to_string())?,
    );
    let section = toml::to_string(&only).map_err(|e| e.to_string())?;
    let out = crate::game::async_tick::replace_section(text, "tt20", &section);
    // The supervisor's own check must still accept the result, and it must say the same.
    match parse(&out) {
        Ok(read) if read == *settings => Ok(out),
        Ok(_) => Err("not saved: the section did not read back the same".into()),
        Err(e) => Err(format!("not saved: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_the_section_reads_as_on() {
        let s = parse("motd = \"x\"\n").unwrap();
        assert!(s.enable);
        assert_ne!(s.active_parts(), 0);
        assert!(!parse("[tt20]\nenable = false\n").unwrap().enable);
    }

    #[test]
    fn a_bad_section_is_refused() {
        assert!(parse("[tt20]\nenable = 1\n").is_err());
        assert!(parse("[tt20]\ntime_acceleration = true\n").is_err());
        assert!(parse("[tt20]\nblock_entity_mask = [\"furnace\"]\n").is_err());
    }

    #[test]
    fn saving_rewrites_only_the_section() {
        let text = "motd = \"x\"\n\n[tt20]\nenable = false\n\n[async]\nenable = true\n";
        let settings = Tt20 {
            enable: true,
            tnt_acceleration: true,
            ..Tt20::default()
        };
        let out = with_section(text, &settings).unwrap();
        assert_eq!(parse(&out).unwrap(), settings);
        let table = toml::from_str::<toml::Table>(&out).unwrap();
        assert_eq!(table["motd"].as_str(), Some("x"));
        assert_eq!(table["async"]["enable"].as_bool(), Some(true));
        // A file with no section gets one appended.
        let out = with_section("motd = \"x\"\n", &settings).unwrap();
        assert_eq!(parse(&out).unwrap(), settings);
    }
}
