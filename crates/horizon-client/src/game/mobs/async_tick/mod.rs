//! The Async mod (github.com/AxalotLDev/Async), built into the dedicated server instead of loaded
//! as a mod (easy-horizon). `server.toml`'s `[async]` turns it on; it is off by default, and once
//! on, every other key starts at Async's own default (`horizon_server_files::async_tick`).
//!
//! What it does while on:
//! - [`mobs`]: the mob loop's turns run ahead on helper threads, each on a copy of its mob and
//!   against the tick-start view of the others, and the serial loop swaps the copy in at the mob's
//!   place. Mobs on the synchronized list, mod entities not on the compatible list, riders,
//!   vehicles and the few types whose turn needs the game itself keep the serial turn.
//! - [`stats`]: what `/async stats` reports.
//! - [`commands`]: `/async config ...` and `/async stats ...`.
//!
//! The rules that keep it safe (see also `mobs`): helpers work only inside one phase of one tick
//! (the `tick-helper` pool's scope joins every part before the pass goes on), so saves, shutdown
//! and player data writes never meet a turn in progress; exactly one copy of a mob goes back into the level, and a discarded copy's events are
//! discarded with it; a helper's panic leaves the original mob untouched.
mod commands;
pub(in crate::game) mod choose;
pub(in crate::game) mod mobs;
mod owner_calls;
/// The block contact hooks a turn ahead hands its level's parts through (`owner_calls.rs`).
pub(in crate::game) use owner_calls::{contact_hooks, restitution_hooks};
pub(in crate::game) mod stats;
#[cfg(test)]
mod mod_tests;

pub(in crate::game) use commands::run as run_command;

use horizon_server_files::async_tick::{AsyncTick, listed};
use horizon_threads::stack_dump::{NoStack, Watched};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

/// The settings in force, replaced whole on a change: readers take the `Arc` once per pass and
/// never hold the lock while they work.
static SETTINGS: RwLock<Option<Arc<AsyncTick>>> = RwLock::new(None);
/// `enable`, readable without the lock on every pass.
static ENABLED: AtomicBool = AtomicBool::new(false);
/// Whether this process is a dedicated server (Async's thread rule takes one fewer otherwise).
static DEDICATED: AtomicBool = AtomicBool::new(false);

/// `mob_tick_bench`'s probe mod (`HORIZON_ASYNC_BENCH_MOD`): counts what it hears, as a boss mod
/// reads and answers its hooks.
#[cfg(feature = "mob-tick-bench")]
mod bench_mod {
    use std::sync::atomic::{AtomicU64, Ordering};
    pub(super) static HEARD: AtomicU64 = AtomicU64::new(0);
    pub(super) struct Probe;
    #[mod_api::__subscriptions]
    impl mod_api::Hooks for Probe {
        fn living_incoming_damage(
            &self,
            _level: &mut dyn mod_api::LevelRandomHost,
            event: &mut mod_api::LivingIncomingDamageEvent<'_>,
        ) -> mod_api::Flow {
            HEARD.fetch_add(1 + (event.entity as u64 & 1), Ordering::Relaxed);
            mod_api::Flow::Continue
        }
        fn living_damage_pre(
            &self,
            _level: &mut dyn mod_api::LevelRandomHost,
            _event: &mut mod_api::LivingDamagePreEvent<'_>,
        ) {
            HEARD.fetch_add(1, Ordering::Relaxed);
        }
        fn living_damage_post(
            &self,
            _level: &mut dyn mod_api::LevelRandomHost,
            _event: &mut mod_api::LivingDamagePostEvent<'_>,
        ) {
            HEARD.fetch_add(1, Ordering::Relaxed);
        }
        fn living_knockback(
            &self,
            _level: &mut dyn mod_api::LevelRandomHost,
            _event: &mut mod_api::LivingKnockbackEvent<'_>,
        ) -> mod_api::Flow {
            HEARD.fetch_add(1, Ordering::Relaxed);
            mod_api::Flow::Continue
        }
        fn living_heal(
            &self,
            _context: &dyn mod_api::LoopContext,
            _event: &mut mod_api::LivingHealEvent,
        ) -> mod_api::Flow {
            HEARD.fetch_add(1, Ordering::Relaxed);
            mod_api::Flow::Continue
        }
    }
}

/// `mob_tick_bench` with its probe mod: every mob is poisoned and regenerates at its first pass, so
/// the mod hears damage and healing in serial and parallel runs alike. Prints what the mod heard every
/// 400 passes.
#[cfg(feature = "mob-tick-bench")]
pub(in crate::game) fn bench_hurt(mobs: &mut horizon_client::join_seq::JoinList<horizon_client::mobs::Mob>) {
    static PASSES: AtomicU64 = AtomicU64::new(0);
    if std::env::var_os("HORIZON_ASYNC_BENCH_MOD").is_none() {
        return;
    }
    for i in 0..mobs.len() {
        let mob = &mut mobs[i];
        if !mob.removed && !mob.has_effect("minecraft:poison") {
            mob.add_effect("minecraft:poison", 1_000_000, 0);
            mob.add_effect("minecraft:regeneration", 1_000_000, 0);
        }
    }
    let passes = PASSES.fetch_add(1, Ordering::Relaxed) + 1;
    if passes % 400 == 0 {
        eprintln!(
            "async bench: {passes} passes, the probe mod heard {} calls",
            bench_mod::HEARD.load(Ordering::Relaxed)
        );
    }
}

/// Tests only: Async on or off, and with `parallel_only` every pass parallel (no timing choice).
#[cfg(test)]
pub(in crate::game) fn set_for_test(enable: bool, parallel_only: bool) {
    install(AsyncTick {
        enable,
        ..AsyncTick::default()
    });
    choose::force_parallel(parallel_only);
    choose::clear();
}

/// `mob_tick_bench` only (the `mob-tick-bench` feature, never in a server build):
/// `HORIZON_ASYNC_BENCH=parallel` turns Async on with every pass parallel, `auto` turns it on with
/// the timed choice (`choose.rs`), anything else leaves it off. Read once, at the first pass.
#[cfg(feature = "mob-tick-bench")]
pub(in crate::game) fn bench_setup() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // `HORIZON_ASYNC_BENCH_MOD=1`: a mod listening to what a boss mod does (incoming, pre and
        // post damage, knockback, healing), installed for the whole process as a server installs its
        // mods, with the game's own hook bridges.
        if std::env::var_os("HORIZON_ASYNC_BENCH_MOD").is_some() {
            let mods: mod_api::Mods =
                vec![mod_api::ModEntry::new("bench_probe", Box::new(bench_mod::Probe))].into();
            // For every thread: the bench builds with the mod API's `testing` feature (an example
            // gets the dev-dependencies), where a plain install is this thread's alone.
            mod_api::__private::install_for_every_thread(mods);
            crate::entry::install_client_hooks();
            eprintln!("async bench: probe mod installed");
        }
        let mode = std::env::var("HORIZON_ASYNC_BENCH").unwrap_or_default();
        if mode == "parallel" || mode == "auto" {
            DEDICATED.store(true, Ordering::Relaxed);
            install(AsyncTick {
                enable: true,
                ..AsyncTick::default()
            });
            choose::force_parallel(mode == "parallel");
        }
    });
}

/// The settings in force (the defaults until `server.toml` was read).
pub(in crate::game) fn settings() -> Arc<AsyncTick> {
    SETTINGS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

/// Whether `[async]` is on.
pub(in crate::game) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

fn install(settings: AsyncTick) {
    ENABLED.store(settings.enable, Ordering::Relaxed);
    *SETTINGS.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(settings));
}

/// How many threads a parallel phase may use, the server thread included.
pub(in crate::game) fn threads() -> usize {
    let machine = std::thread::available_parallelism().map_or(1, usize::from);
    settings().parallelism(machine, DEDICATED.load(Ordering::Relaxed))
}

/// The dedicated server's start: reads `[async]` from `server.toml` in the server folder.
/// A section that doesn't parse keeps Async off and says why; the supervisor has already
/// refused to start a game with such a file, so this only covers a game started by hand.
pub(in crate::game) fn load_from_server_toml() {
    DEDICATED.store(true, Ordering::Relaxed);
    match read_server_toml() {
        Ok(settings) => {
            describe(&settings);
            install(settings);
        }
        Err(e) => {
            log::warn!("Async: server.toml [async] is not valid, Async stays off: {e}");
            install(AsyncTick {
                enable: false,
                ..AsyncTick::default()
            });
        }
    }
}

fn read_server_toml() -> Result<AsyncTick, String> {
    let text = match std::fs::read_to_string("server.toml") {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    parse(&text)
}

/// The `[async]` section of a whole `server.toml`, checked; the defaults when it has none.
fn parse(text: &str) -> Result<AsyncTick, String> {
    let mut table = toml::from_str::<toml::Table>(text).map_err(|e| e.to_string())?;
    let section = table
        .remove("async")
        .map(|s| s.try_into::<AsyncTick>().map_err(|e| format!("[async]: {e}")))
        .transpose()?;
    AsyncTick::checked(section)
}

fn describe(settings: &AsyncTick) {
    if settings.enable {
        log::info!(
            "Async: on, {} threads, synchronized entities [{}], async spawn {}, async random ticks {} (server.toml [async])",
            settings.parallelism(
                std::thread::available_parallelism().map_or(1, usize::from),
                DEDICATED.load(Ordering::Relaxed)
            ),
            settings.synchronized_entities.join(", "),
            settings.async_spawn,
            settings.async_random_ticks,
        );
    }
}

/// `/async config reload`: `server.toml` read again. On an error the settings stay as they were.
pub(in crate::game) fn reload() -> Result<(), String> {
    let settings = read_server_toml()?;
    describe(&settings);
    install(settings);
    Ok(())
}

/// A change made by a command: applied now, then written to `server.toml` so it outlives a
/// restart. The new settings apply even when the file can't be written (the error says so).
pub(in crate::game) fn change(edit: impl FnOnce(&mut AsyncTick)) -> Result<(), String> {
    let mut next = (*settings()).clone();
    edit(&mut next);
    next.check()?;
    let saved = save_section(&next);
    install(next);
    saved
}

/// Rewrites only `server.toml`'s `[async]` section (or appends one), keeping every other line as
/// it was. Written to a temporary file first, then renamed over the old one, so a crash mid-write
/// never leaves a cut-off `server.toml`.
fn save_section(settings: &AsyncTick) -> Result<(), String> {
    let path = std::path::Path::new("server.toml");
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("server.toml: {e}")),
    };
    let mut only = toml::Table::new();
    only.insert(
        "async".into(),
        toml::Value::try_from(settings).map_err(|e| e.to_string())?,
    );
    let section = toml::to_string(&only).map_err(|e| e.to_string())?;
    let out = replace_section(&text, "async", &section);
    // The supervisor's own check must still accept the result.
    parse(&out).map_err(|e| format!("not saved: {e}"))?;
    let tmp = path.with_extension("toml.async-tmp");
    std::fs::write(&tmp, out).map_err(|e| format!("server.toml: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("server.toml: {e}")
    })
}

/// `text` with its `[name]` table (header to the next table header) replaced by `section`, or
/// with `section` appended when there is none.
pub(in crate::game) fn replace_section(text: &str, name: &str, section: &str) -> String {
    let header = format!("[{name}]");
    let lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines.iter().position(|l| l.trim() == header) else {
        let mut out = text.to_owned();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(section);
        return out;
    };
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |i| start + 1 + i);
    let mut out = String::with_capacity(text.len() + section.len());
    for l in &lines[..start] {
        out.push_str(l);
        out.push('\n');
    }
    out.push_str(section);
    if end < lines.len() {
        out.push('\n');
        for l in &lines[end..] {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// Whether a mob of type `id` (`namespace:path`) must keep the serial turn, by Async's
/// `TickingPolicy`: on the synchronized list, or a mod's type not on the compatible list. The
/// types whose turn needs more than the mob loop's view are kept serial elsewhere ([`mobs`]).
pub(in crate::game) fn ticks_serially(settings: &AsyncTick, id: &str) -> bool {
    let vanilla = id.starts_with("minecraft:");
    (!vanilla && !listed(&settings.compatible_entities, id))
        || listed(&settings.synchronized_entities, id)
}

/// The helpers of a parallel phase in progress, for the watchdog's hang report (Async adds every
/// thread's stack to it): when the server thread hangs waiting for them, theirs say why.
static HELPERS: Mutex<Vec<(u64, String, Watched)>> = Mutex::new(Vec::new());
static NEXT_HELPER: AtomicU64 = AtomicU64::new(0);

/// A helper's entry in [`HELPERS`], removed when the helper's work ends (also by a panic).
pub(in crate::game) struct HelperWatch(u64);

/// Lists the calling helper thread until the returned guard drops.
pub(in crate::game) fn watch_helper() -> HelperWatch {
    let id = NEXT_HELPER.fetch_add(1, Ordering::Relaxed);
    let name = std::thread::current()
        .name()
        .unwrap_or("async helper")
        .to_owned();
    let watched = Watched::current();
    HELPERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((id, name, watched));
    HelperWatch(id)
}

impl Drop for HelperWatch {
    fn drop(&mut self) {
        HELPERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, ..)| *id != self.0);
    }
}

/// The watchdog's report of the server thread's stack, followed by the stacks of the Async helpers
/// running at the time. The list is copied before any stack is read, so the watchdog waits on a
/// helper with no lock held, and a helper that ends meanwhile just answers with no stack.
pub(in crate::game) fn with_helper_stacks(
    server: Result<String, NoStack>,
    wait: Duration,
) -> Result<String, NoStack> {
    let helpers: Vec<(String, Watched)> = HELPERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(_, name, watched)| (name.clone(), *watched))
        .collect();
    if helpers.is_empty() {
        return server;
    }
    let mut text = match &server {
        Ok(stack) => stack.clone(),
        Err(why) => format!("(the server thread's stack: {why})\n"),
    };
    text.push_str("\nAsync helper threads:\n");
    for (name, watched) in helpers {
        match watched.stack(wait) {
            Ok(stack) => {
                text.push_str(&format!("\"{name}\":\n{stack}\n"));
            }
            Err(why) => text.push_str(&format!("\"{name}\": {why}\n")),
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_leaves_the_list_when_its_guard_drops() {
        let before = HELPERS.lock().unwrap().len();
        let guard = watch_helper();
        assert_eq!(HELPERS.lock().unwrap().len(), before + 1);
        drop(guard);
        assert_eq!(HELPERS.lock().unwrap().len(), before);
        assert_eq!(
            with_helper_stacks(Ok("server".into()), Duration::from_millis(1)),
            Ok("server".into())
        );
    }

    #[test]
    fn a_section_is_replaced_and_the_rest_kept() {
        let text = "[server]\nname = \"x\"\n\n[async]\nenable = false\n\n[regions]\nenabled = true\n";
        let out = replace_section(text, "async", "[async]\nenable = true\n");
        assert_eq!(
            out,
            "[server]\nname = \"x\"\n\n[async]\nenable = true\n\n[regions]\nenabled = true\n"
        );
    }

    #[test]
    fn a_missing_section_is_appended() {
        let out = replace_section("[server]\nname = \"x\"", "async", "[async]\nenable = true\n");
        assert_eq!(out, "[server]\nname = \"x\"\n\n[async]\nenable = true\n");
    }

    #[test]
    fn mod_entities_tick_serially_unless_compatible() {
        let mut s = AsyncTick::default();
        assert!(ticks_serially(&s, "minecraft:item"));
        assert!(!ticks_serially(&s, "minecraft:villager"));
        assert!(ticks_serially(&s, "mymod:golem"));
        s.compatible_entities.push("mymod:*".into());
        assert!(!ticks_serially(&s, "mymod:golem"));
        s.synchronized_entities.push("mymod:golem".into());
        assert!(ticks_serially(&s, "mymod:golem"));
    }
}
