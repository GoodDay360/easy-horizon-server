//! Async with a mod loaded: a probe mod hears the damage, heal and effect expiry hooks of mobs
//! ticking on helper threads, and every call must run on the server thread, the same calls as a serial pass, with the
//! mod's answers taking effect.
//!
//! The mod is installed for every thread (`mod_api::__private::install_for_every_thread`), as a
//! server installs its mods, so the helper threads see it: a test's own installs are per thread
//! (`TEST_MODS`) and would be invisible to them. That needs a process of its own (`run_fresh_cases`).
use crate::game::native_entity_refs::tests::{run_fresh_cases, with_game};
use horizon_client::mobs::Mob;
use horizon_core::geometry::Vec3;
use mod_api::{
    Hooks, LevelRandomHost, LivingDamagePostEvent, LivingDamagePreEvent, LivingHealEvent,
    LivingIncomingDamageEvent,
};
use std::sync::Mutex;

/// The mob whose incoming hits the probe cancels.
const SPARED: i32 = 3;

/// A level attachment the probe counts every incoming hit in: a hook run for a helper must write the
/// level's real attachments, so after a pass the count is the number of hits, serial or parallel.
static HITS: mod_api::AttachmentType<i32> = mod_api::AttachmentType {
    namespace: "async_probe",
    name: "hits",
    default: || 0,
    codec: None,
    copy_on_death: false,
    sync: false,
};

/// One hook call: the hook, the entity, the amount it saw, and the thread it ran on.
type Call = (&'static str, i32, u32, std::thread::ThreadId);

static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());

fn record(hook: &'static str, entity: i32, amount: f32) {
    CALLS.lock().unwrap().push((
        hook,
        entity,
        amount.to_bits(),
        std::thread::current().id(),
    ));
}

struct Probe;

#[mod_api::__subscriptions]
impl Hooks for Probe {
    fn living_incoming_damage(
        &self,
        level: &mut dyn LevelRandomHost,
        event: &mut LivingIncomingDamageEvent<'_>,
    ) -> mod_api::Flow {
        record("incoming", event.entity, event.container.new_damage());
        let hits = HITS.get(level.attachments(), mod_api::Holder::Level).unwrap();
        HITS.set(level.attachments(), mod_api::Holder::Level, hits + 1)
            .unwrap();
        if event.entity == SPARED {
            return mod_api::Flow::Cancel;
        }
        mod_api::Flow::Continue
    }
    fn living_damage_pre(&self, _level: &mut dyn LevelRandomHost, event: &mut LivingDamagePreEvent<'_>) {
        record("pre", event.entity, event.container.new_damage());
    }
    fn living_damage_post(
        &self,
        _level: &mut dyn LevelRandomHost,
        event: &mut LivingDamagePostEvent<'_>,
    ) {
        record("post", event.entity, event.container.new_damage());
    }
    fn living_heal(
        &self,
        _context: &dyn mod_api::LoopContext,
        event: &mut LivingHealEvent,
    ) -> mod_api::Flow {
        record("heal", event.entity as i32, event.amount);
        mod_api::Flow::Continue
    }
    fn mob_effect_expired(
        &self,
        _host: &dyn mod_api::Host,
        event: &mut mod_api::MobEffectExpiredEvent,
    ) -> mod_api::Flow {
        record("expired", event.entity.entity().id() as i32, event.amplifier as f32);
        mod_api::Flow::Continue
    }
}

/// Passive mobs on a stone floor, each poisoned and regenerating: damage and healing come on a fixed
/// schedule inside each mob's own turn, with no attack between mobs and nothing random.
fn place_mobs(game: &mut crate::game::Game<'_>, count: u32) {
    let stone = game
        .pack
        .assets
        .registry
        .default_state("minecraft:stone")
        .unwrap();
    for x in -2..=2 {
        for z in -2..=2 {
            let mut chunk = horizon_client::chunk::Chunk::empty(x, z);
            chunk.lit = true;
            game.world.chunks.insert((x, z), std::sync::Arc::new(chunk));
        }
    }
    for x in -32..32 {
        for z in -32..32 {
            game.world.set(x, 63, z, stone).unwrap();
        }
    }
    game.mobs.clear();
    HITS.set(&mut game.world.attachments, mod_api::Holder::Level, 0)
        .unwrap();
    game.world.attachment_syncs.clear();
    game.player = Some(
        horizon_client::motion::PlayerMotion::new(game.motion, Vec3::new(0.5, 64.0, 0.5)).unwrap(),
    );
    game.tickets.update(None);
    let kinds = ["minecraft:pig", "minecraft:cow", "minecraft:sheep"];
    for id in 1..=count {
        let kind = game
            .res
            .mob_types()
            .get(kinds[id as usize % kinds.len()])
            .unwrap()
            .clone();
        let at = Vec3::new(
            f64::from((id % 12) as i32 * 4 - 24) + 0.5,
            64.0,
            f64::from((id / 12) as i32 * 4 - 24) + 0.5,
        );
        let mut mob = Mob::new(id, kind, at, 0.0);
        mob.persistent = true;
        mob.health = mob.attrs.max_health - 4.0;
        mob.add_effect("minecraft:poison", 400, 0);
        mob.add_effect("minecraft:regeneration", 400, 0);
        // Runs out inside the run: the expiry hook fires in the turn.
        mob.add_effect("minecraft:speed", 60, 0);
        game.mobs.push(mob);
    }
}

/// Ticks `ticks` mob passes; returns each mob's health after, how many of the passes' turns ran in
/// parallel, and the level's hit count with whether its attachments were marked for sync.
fn run(game: &mut crate::game::Game<'_>, ticks: u32) -> (Vec<(u32, u32)>, u32, (i32, bool)) {
    let mut parallel = 0;
    for _ in 0..ticks {
        game.world.game_time += 1;
        game.tick_mobs().unwrap();
        let (levels, ..) = super::stats::snapshot();
        parallel += levels.iter().map(|(_, c)| c.parallel).sum::<u32>();
    }
    let mut health: Vec<_> = game
        .mobs
        .iter()
        .map(|m| (m.id, m.health.to_bits()))
        .collect();
    health.sort_unstable();
    let hits = HITS
        .get(&mut game.world.attachments, mod_api::Holder::Level)
        .unwrap();
    let synced = game.world.attachment_syncs.contains(&mod_api::Holder::Level);
    (health, parallel, (hits, synced))
}

/// The calls per entity, in their order, without the threads.
fn per_entity(calls: &[Call]) -> std::collections::BTreeMap<i32, Vec<(&'static str, u32)>> {
    let mut by = std::collections::BTreeMap::<i32, Vec<(&'static str, u32)>>::new();
    for &(hook, entity, amount, _) in calls {
        by.entry(entity).or_default().push((hook, amount));
    }
    by
}

#[test]
#[ignore = "daily"]
fn a_mods_damage_and_heal_hooks_run_on_the_server_thread_as_in_a_serial_pass() {
    if run_fresh_cases(
        "game::async_tick::mod_tests::a_mods_damage_and_heal_hooks_run_on_the_server_thread_as_in_a_serial_pass",
        "HORIZON_ASYNC_MOD_TEST_CHILD",
        &["run"],
    ) {
        return;
    }
    let mods: mod_api::Mods = vec![mod_api::ModEntry::new("async_probe", Box::new(Probe))].into();
    // For every thread, as a server installs them: a test's own `install` is its thread's alone,
    // which the helpers wouldn't see.
    assert!(mod_api::__private::install_for_every_thread(mods.clone()));
    crate::game::api_values::install_parts(&mods).unwrap();
    // The game's own bridges for the hooks a turn asks through its loop context (healing among
    // them), as the executable installs them at start.
    crate::entry::install_client_hooks();
    const MOBS: u32 = 120;
    // Poison hurts every 25 ticks at level I and regeneration heals every 50: 120 ticks hold
    // several of each for every mob.
    const TICKS: u32 = 120;
    with_game(|game| {
        let server_thread = std::thread::current().id();

        super::set_for_test(false, false);
        place_mobs(game, MOBS);
        CALLS.lock().unwrap().clear();
        let (serial_health, serial_parallel, serial_hits) = run(game, TICKS);
        let serial_calls = std::mem::take(&mut *CALLS.lock().unwrap());
        assert_eq!(serial_parallel, 0, "Async off: no turn ran ahead");

        super::set_for_test(true, true);
        place_mobs(game, MOBS);
        let (parallel_health, parallel_turns, parallel_hits) = run(game, TICKS);
        let parallel_calls = std::mem::take(&mut *CALLS.lock().unwrap());
        super::set_for_test(false, false);

        assert!(
            parallel_turns > MOBS * TICKS / 2,
            "most turns ran in parallel: {parallel_turns} of {}",
            MOBS * TICKS
        );
        assert!(
            ["incoming", "pre", "post", "heal", "expired"]
                .iter()
                .all(|h| serial_calls.iter().any(|c| c.0 == *h)),
            "the scenario fires every hook: {:?}",
            ["incoming", "pre", "post", "heal", "expired"].map(|h| (
                h,
                serial_calls.iter().filter(|c| c.0 == h).count()
            ))
        );
        for call in &parallel_calls {
            assert_eq!(call.3, server_thread, "a hook ran off the server thread: {call:?}");
        }
        assert_eq!(
            per_entity(&parallel_calls),
            per_entity(&serial_calls),
            "every mob hears the same calls in parallel as serially"
        );
        assert_eq!(parallel_health, serial_health, "the same health after the same hits");
        let incoming = serial_calls.iter().filter(|c| c.0 == "incoming").count() as i32;
        assert_eq!(serial_hits, (incoming, true), "serial: every hit counted in the level");
        assert_eq!(
            parallel_hits, serial_hits,
            "parallel: the hooks run for helpers wrote the level's real attachments"
        );
        let spared = parallel_health
            .iter()
            .find(|(id, _)| *id == SPARED as u32)
            .map(|(_, h)| f32::from_bits(*h))
            .unwrap();
        assert!(
            serial_calls
                .iter()
                .filter(|c| c.1 == SPARED && c.0 == "post")
                .count()
                == 0,
            "the cancelled hits of the spared mob never reach post"
        );
        assert!(spared > 0.0, "the spared mob lives");
    });
}
