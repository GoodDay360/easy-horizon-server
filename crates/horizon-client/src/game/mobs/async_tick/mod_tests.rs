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

/// The second probe: the hooks routed in the second stage, each of which used to keep a level's
/// pass serial: the despawn event, target changes, an entity part's goal, a block part's friction,
/// step and fall, and the pre-tick event's cancel (a canceled mob must take no turn ahead).
mod routed {
    use super::super::super::Game;
    use crate::game::native_entity_refs::tests::{run_fresh_cases, with_game};
    use horizon_client::mobs::Mob;
    use horizon_core::geometry::Vec3;
    use std::sync::Mutex;

    /// The mob the despawn answer removes.
    const DESPAWNED: u32 = 5;
    /// The mob whose ticks the pre-tick event cancels.
    const FROZEN: u32 = 7;
    /// The zombies' ids start here: they hunt the player, so their calls are compared by presence.
    const ZOMBIES: u32 = 900;

    /// The landings the stone's part heard, counted in the level: a part run for a helper must
    /// write the level's real attachments.
    static FALLS: mod_api::AttachmentType<i32> = mod_api::AttachmentType {
        namespace: "async_probe_routed",
        name: "falls",
        default: || 0,
        codec: None,
        copy_on_death: false,
        sync: false,
    };

    type Call = (&'static str, u32, std::thread::ThreadId);
    static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());

    fn record(hook: &'static str, entity: u32) {
        CALLS
            .lock()
            .unwrap()
            .push((hook, entity, std::thread::current().id()));
    }

    struct Watch;
    impl mod_api::Goal for Watch {
        fn name(&self) -> &'static str {
            "AsyncProbeWatch"
        }
        fn flags(&self) -> mod_api::GoalFlags {
            mod_api::GoalFlags::MOVE
        }
        fn can_use(&mut self, cx: &mut mod_api::GoalContext<'_>) -> bool {
            record("goal", cx.mob().entity().id());
            false
        }
    }

    struct Parts;
    #[mod_api::horizon_part]
    impl mod_api::EntityPart for Parts {
        fn register_goals(&self, goals: &mut mod_api::GoalRegistrar<'_>) {
            goals.add_goal(0, Watch);
        }
    }
    #[mod_api::horizon_part]
    impl mod_api::BlockPart for Parts {
        fn friction(&self, _: &dyn mod_api::LoopContext, event: &mut mod_api::FrictionEvent<'_>) {
            record("friction", event.entity);
        }
        fn step_on(&self, event: &mut mod_api::StepOnEvent<'_>) {
            record("step", event.entity.id());
        }
        fn fall_on(
            &self,
            host: &mut dyn mod_api::LevelRandomHost,
            event: &mut mod_api::FallOnEvent<'_>,
        ) {
            record("fall", event.entity as u32);
            let falls = FALLS.get(host.attachments(), mod_api::Holder::Level).unwrap();
            FALLS
                .set(host.attachments(), mod_api::Holder::Level, falls + 1)
                .unwrap();
        }
    }

    struct Probe;
    #[mod_api::__subscriptions]
    impl mod_api::Hooks for Probe {
        fn register(&self, r: &mut dyn mod_api::Registrar, _: &mod_api::RegistrationContext) {
            r.entity_part("minecraft:pig", Parts);
            let stone = r.block_key("minecraft:stone");
            r.block_part(stone, Parts);
        }
        fn mob_despawn(&self, _: &dyn mod_api::Host, event: &mut mod_api::MobDespawnEvent<'_>) {
            let id = event.mob.entity().id();
            record("despawn", id);
            if id == DESPAWNED {
                *event.result = mod_api::Despawn::Allow;
            }
        }
        fn living_change_target(
            &self,
            _: &dyn mod_api::Host,
            event: &mut mod_api::LivingChangeTargetEvent<'_>,
        ) -> mod_api::Flow {
            record("target", event.mob.entity().id());
            mod_api::Flow::Continue
        }
        fn entity_tick_listened(
            &self,
            _: &mut dyn mod_api::ServerHost,
            event: &mut mod_api::EntityTickListenedEvent,
        ) {
            event.listened = true;
        }
        fn entity_tick_pre(
            &self,
            _: &mut dyn mod_api::ServerHost,
            event: &mut mod_api::EntityTickPreEvent<'_>,
        ) -> mod_api::Flow {
            if event.entity == FROZEN {
                return mod_api::Flow::Cancel;
            }
            mod_api::Flow::Continue
        }
    }

    /// Passive mobs dropped three blocks onto a stone floor (pigs carry the part's goal), a few
    /// zombies around the player, all persistent.
    fn place_mobs(game: &mut Game<'_>, count: u32) {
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
        FALLS
            .set(&mut game.world.attachments, mod_api::Holder::Level, 0)
            .unwrap();
        game.world.attachment_syncs.clear();
        game.player = Some(
            horizon_client::motion::PlayerMotion::new(game.motion, Vec3::new(0.5, 64.0, 0.5))
                .unwrap(),
        );
        game.tickets.update(None);
        // Monsters leave a peaceful world at once.
        game.world.health_rules.difficulty = horizon_world::food::Difficulty::Normal;
        // A step part answers only in an open world's epoch, as a server's loop context has it.
        std::sync::Arc::make_mut(&mut game.loop_context).prediction_epoch =
            game.native_lifecycle.epoch().map(|e| e.get());
        let kinds = ["minecraft:pig", "minecraft:cow", "minecraft:sheep"];
        let types = game.res.mob_types();
        for id in 1..=count {
            let kind = types.get(kinds[id as usize % kinds.len()]).unwrap().clone();
            let at = Vec3::new(
                f64::from((id % 12) as i32 * 4 - 24) + 0.5,
                67.0,
                f64::from((id / 12) as i32 * 4 - 24) + 0.5,
            );
            let mut mob = Mob::new(id, kind, at, 0.0);
            mob.persistent = true;
            game.mobs.push(mob);
        }
        let zombie = types.get("minecraft:zombie").unwrap().clone();
        for (k, (x, z)) in [(-6.0, -6.0), (6.0, -6.0), (-6.0, 6.0), (6.0, 6.0)]
            .into_iter()
            .enumerate()
        {
            let mut mob = Mob::new(
                ZOMBIES + k as u32,
                zombie.clone(),
                Vec3::new(x + 0.5, 64.0, z + 0.5),
                0.0,
            );
            mob.persistent = true;
            game.mobs.push(mob);
            // A villager beside each zombie, which hunts it.
            let villager = types.get("minecraft:villager").unwrap().clone();
            let mut mob = Mob::new(
                ZOMBIES + 10 + k as u32,
                villager,
                Vec3::new(x + 2.5, 64.0, z + 0.5),
                0.0,
            );
            mob.persistent = true;
            game.mobs.push(mob);
        }
    }

    /// Ticks `ticks` passes; returns the mobs left with their heights, the parallel turns, and the
    /// level's fall count.
    fn run(game: &mut Game<'_>, ticks: u32) -> (Vec<(u32, u64)>, u32, i32) {
        let mut parallel = 0;
        for _ in 0..ticks {
            game.world.game_time += 1;
            // A server ticks its levels in their contact scope: block contacts answer there only.
            horizon_client::block_contact::in_level(Some("minecraft:overworld"), || {
                game.tick_mobs().unwrap();
            });
            let (levels, ..) = super::super::stats::snapshot();
            parallel += levels.iter().map(|(_, c)| c.parallel).sum::<u32>();
        }
        let mut left: Vec<_> = game
            .mobs
            .iter()
            .map(|m| (m.id, m.position.y.to_bits()))
            .collect();
        left.sort_unstable();
        let falls = FALLS
            .get(&mut game.world.attachments, mod_api::Holder::Level)
            .unwrap();
        (left, parallel, falls)
    }

    /// The passive mobs' calls of `hooks`, per mob, in their order.
    fn per_mob(
        calls: &[Call],
        hooks: &[&str],
    ) -> std::collections::BTreeMap<u32, Vec<&'static str>> {
        let mut by = std::collections::BTreeMap::<u32, Vec<&'static str>>::new();
        for &(hook, entity, _) in calls {
            if entity < ZOMBIES && hooks.contains(&hook) {
                by.entry(entity).or_default().push(hook);
            }
        }
        by
    }

    fn count(calls: &[Call], hook: &str) -> usize {
        calls.iter().filter(|c| c.0 == hook).count()
    }

    #[test]
    #[ignore = "daily"]
    fn b_the_routed_hooks_run_on_the_server_thread_and_keep_the_pass_parallel() {
        if run_fresh_cases(
            "game::async_tick::mod_tests::routed::b_the_routed_hooks_run_on_the_server_thread_and_keep_the_pass_parallel",
            "HORIZON_ASYNC_MOD_TEST_CHILD",
            &["run"],
        ) {
            return;
        }
        let mods: mod_api::Mods =
            vec![mod_api::ModEntry::new("async_probe_routed", Box::new(Probe))].into();
        assert!(mod_api::__private::install_for_every_thread(mods.clone()));
        crate::game::api_values::install_parts(&mods).unwrap();
        crate::entry::install_client_hooks();
        crate::game::native_hooks::install_block_contact_hooks();
        const MOBS: u32 = 120;
        const TICKS: u32 = 60;
        with_game(|game| {
            let server_thread = std::thread::current().id();

            super::super::set_for_test(false, false);
            place_mobs(game, MOBS);
            CALLS.lock().unwrap().clear();
            let (serial_left, serial_parallel, serial_falls) = run(game, TICKS);
            let serial_calls = std::mem::take(&mut *CALLS.lock().unwrap());
            assert_eq!(serial_parallel, 0, "Async off: no turn ran ahead");

            super::super::set_for_test(true, true);
            place_mobs(game, MOBS);
            let (parallel_left, parallel_turns, parallel_falls) = run(game, TICKS);
            let parallel_calls = std::mem::take(&mut *CALLS.lock().unwrap());
            super::super::set_for_test(false, false);

            let hooks = ["despawn", "target", "goal", "friction", "step", "fall"];
            assert!(
                hooks.iter().all(|h| count(&serial_calls, h) > 0),
                "the scenario fires every hook: {:?}",
                hooks.map(|h| (h, count(&serial_calls, h)))
            );
            assert!(
                parallel_turns > MOBS * TICKS / 2,
                "most turns ran in parallel with every routed hook listened: {parallel_turns} of {}",
                MOBS * TICKS
            );
            for call in &parallel_calls {
                assert_eq!(call.2, server_thread, "a hook ran off the server thread: {call:?}");
            }
            assert!(
                hooks.iter().all(|h| count(&parallel_calls, h) > 0),
                "every hook fires in parallel too: {:?}",
                hooks.map(|h| (h, count(&parallel_calls, h)))
            );
            assert_eq!(
                per_mob(&parallel_calls, &["despawn", "goal", "fall"]),
                per_mob(&serial_calls, &["despawn", "goal", "fall"]),
                "every passive mob hears the same despawn, goal and landing calls in parallel"
            );
            assert_eq!(serial_falls, count(&serial_calls, "fall") as i32);
            assert_eq!(
                parallel_falls, serial_falls,
                "the landings' part wrote the level's real attachments"
            );
            for left in [&serial_left, &parallel_left] {
                assert!(
                    left.iter().all(|(id, _)| *id != DESPAWNED),
                    "the despawn answer removed its mob"
                );
                let frozen = left.iter().find(|(id, _)| *id == FROZEN).unwrap();
                assert_eq!(
                    f64::from_bits(frozen.1),
                    67.0,
                    "the canceled mob never ticked, so never fell"
                );
            }
            assert!(
                parallel_calls.iter().all(|c| c.1 != FROZEN || c.0 == "despawn"),
                "the canceled mob took no turn ahead"
            );
        });
    }
}
