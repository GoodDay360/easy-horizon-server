//! tt20 on, at a measured 10 TPS with one missed tick: every hook the game asks gives tt20's
//! answer, the same on Async's helper threads as serially, and vanilla's again once tt20 is off.
//!
//! tt20's settings and meter are the whole process's (`horizon_core::tt20`), so the test runs in a
//! process of its own (`run_fresh_cases`): other tests running beside it never see tt20 on.
use crate::game::native_entity_refs::tests::{run_fresh_cases, with_game};
use horizon_client::items::ItemStack;
use horizon_client::mobs::Mob;
use horizon_core::geometry::Vec3;
use horizon_core::tt20::{self as core, Part};
use horizon_server_files::tt20::Tt20;

/// Two tick ends 100 ms apart: 10 TPS (the average of 20 and 10 is 15, and the lower counts), and
/// the 50 ms over a tick's length make one missed tick. Nothing feeds the meter while the test
/// runs, so every tick after reads the same.
fn at_ten_tps() {
    let mut meter = super::METER.lock().unwrap();
    *meter = core::Meter::new();
    meter.tick(1_000);
    meter.tick(1_100);
}

fn all_on() -> Tt20 {
    Tt20 {
        enable: true,
        block_entity_acceleration: true,
        tnt_acceleration: true,
        ..Tt20::default()
    }
}

/// tt20 off (the default is on).
fn off() -> Tt20 {
    Tt20 {
        enable: false,
        ..Tt20::default()
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-6
}

/// A flat stone floor with a baby cow, an adult cow on a breeding pause, and a poisoned pig.
fn place_mobs(game: &mut crate::game::Game<'_>) {
    let stone = game
        .pack
        .assets
        .registry
        .default_state("minecraft:stone")
        .unwrap();
    for x in -1..=1 {
        for z in -1..=1 {
            let mut chunk = horizon_client::chunk::Chunk::empty(x, z);
            chunk.lit = true;
            game.world.chunks.insert((x, z), std::sync::Arc::new(chunk));
        }
    }
    for x in -16..16 {
        for z in -16..16 {
            game.world.set(x, 63, z, stone).unwrap();
        }
    }
    game.mobs.clear();
    game.player = Some(
        horizon_client::motion::PlayerMotion::new(game.motion, Vec3::new(0.5, 64.0, 0.5)).unwrap(),
    );
    game.tickets.update(None);
    for (id, kind, age) in [(1, "minecraft:cow", -24_000), (2, "minecraft:cow", 6_000), (3, "minecraft:pig", 0)] {
        let kind = game.res.mob_types().get(kind).unwrap().clone();
        let mut mob = Mob::new(id, kind, Vec3::new(f64::from(id as i32 * 4) + 0.5, 64.0, 0.5), 0.0);
        mob.persistent = true;
        mob.extra.age = age;
        if id == 3 {
            mob.add_effect("minecraft:slowness", 400, 0);
        }
        game.mobs.push(mob);
    }
}

/// Each mob's age and the pig's slowness left after `ticks` mob passes.
fn run_mobs(game: &mut crate::game::Game<'_>, ticks: u32) -> (Vec<i32>, i32) {
    place_mobs(game);
    for _ in 0..ticks {
        game.world.game_time += 1;
        game.tick_mobs().unwrap();
    }
    let mob = |id| game.mobs.iter().find(|m| m.id == id).unwrap();
    let ages = (1..=2).map(|id| mob(id).extra.age).collect();
    let slowness = mob(3)
        .extra
        .effects
        .iter()
        .find(|e| e.id == "minecraft:slowness")
        .map_or(0, |e| e.duration);
    (ages, slowness)
}

#[test]
#[ignore = "daily"]
fn tt20s_hooks_answer_at_a_low_tps_and_vanilla_when_off() {
    if run_fresh_cases(
        "game::tt20::behaviour_tests::tt20s_hooks_answer_at_a_low_tps_and_vanilla_when_off",
        "HORIZON_TT20_TEST_CHILD",
        &["run"],
    ) {
        return;
    }
    with_game(|game| {
        let bread = ItemStack::new("minecraft:bread", 1);
        let potion = ItemStack::new("minecraft:potion", 1);
        let held = ["minecraft:trident", "minecraft:shield", "minecraft:bow", "minecraft:crossbow"]
            .map(|id| ItemStack::new(id, 1));
        let bread_time = game.use_duration(&bread);
        let potion_time = game.use_duration(&potion);
        let held_times = held.clone().map(|s| game.use_duration(&s));
        let rule = game.level_rules().random_tick_speed;
        let half_pull = crate::game::item_use::bow_release_power(true, 10, false).unwrap();
        let (vanilla_ages, vanilla_slowness) = run_mobs(game, 10);
        assert_eq!(bread_time, 32);
        assert_eq!(vanilla_ages, [-24_000 + 10, 6_000 - 10]);
        assert_eq!(vanilla_slowness, 400 - 10);

        super::install(all_on());
        at_ten_tps();
        assert_eq!(core::accurate_tps(), 10.0);
        assert_eq!(core::missed(Part::Pickup), 1);

        // Timers: half as long at 10 TPS, rounded up.
        assert_eq!(game.use_duration(&bread), 16);
        assert_eq!(game.use_duration(&potion), (potion_time + 1) / 2);
        assert_eq!(held.clone().map(|s| game.use_duration(&s)), held_times, "held uses keep 72000");
        game.add_cooldown("minecraft:ender_pearl".into(), 20);
        let pearl = game
            .cooldowns
            .remaining()
            .find(|(group, _)| &***group == "minecraft:ender_pearl")
            .map(|(_, ticks)| ticks);
        assert_eq!(pearl, Some(10));
        assert_eq!(core::ticks(Part::Crossbow, 25), 13);
        assert_eq!(core::ticks(Part::Iframe, 20), 10);
        assert_eq!(core::ticks_f32(Part::Iframe, 10.0), 5.0);
        assert_eq!(core::ticks_i64(Part::Warden, 1200), 600);
        assert_eq!(core::ticks(Part::Shrieker, 90), 45);
        assert_eq!(core::ticks(Part::Fluid, 5), 3);

        // Amounts per tick: twice as much, a dig never a whole block, a pull never above full.
        assert!(close(super::destroy_progress(0.25), 0.5));
        assert!(super::destroy_progress(0.9) < 1.0);
        assert_eq!(super::destroy_progress(1.0), 1.0);
        let pulled = crate::game::item_use::bow_release_power(true, 10, false).unwrap();
        assert!(close(pulled, half_pull * 2.0), "{pulled} vs {half_pull}");
        assert_eq!(crate::game::item_use::bow_release_power(true, 20, false), Some(1.0));
        assert_eq!(game.level_rules().random_tick_speed, rule * 2);

        // Missed ticks added: sleeping, a portal, the mobs' timers and effects.
        assert_eq!(crate::game::tick_sleep_timer(50, true), 52);
        assert_eq!(crate::game::tick_sleep_timer(99, true), 100);
        assert_eq!(crate::game::tick_sleep_timer(100, false), 101, "waking up is not sped up");
        let mut portal = horizon_client::nether_portal::Process {
            entry: horizon_core::position::BlockPos::new(0, 64, 0),
            time: 0,
            inside: true,
        };
        assert!(!portal.process(true, 80));
        assert_eq!(portal.time, 2);
        let (ages, slowness) = run_mobs(game, 10);
        assert_eq!(ages, [-24_000 + 20, 6_000 - 20], "a baby grows and a pause ends twice as fast");
        assert_eq!(slowness, 400 - 20, "effects tick twice a tick");

        // The same on Async's helper threads.
        crate::game::async_tick::set_for_test(true, true);
        let parallel = run_mobs(game, 10);
        crate::game::async_tick::set_for_test(false, false);
        assert_eq!(parallel, (ages, slowness), "Async's helpers read the same tt20 values");

        // Off again: vanilla everywhere, the meter still reading 10 TPS.
        super::install(off());
        assert_eq!(core::missed(Part::Pickup), 0);
        assert_eq!(game.use_duration(&bread), 32);
        assert_eq!(game.level_rules().random_tick_speed, rule);
        assert_eq!(super::destroy_progress(0.25), 0.25);
        assert_eq!(
            crate::game::item_use::bow_release_power(true, 10, false),
            Some(half_pull)
        );
        assert_eq!(crate::game::tick_sleep_timer(50, true), 51);
        assert_eq!(run_mobs(game, 10), (vanilla_ages, vanilla_slowness));
        // The two switches tt20 reads with the rest off.
        assert!(core::vanilla_lagback() && core::watchdog());
        super::install(Tt20 {
            vanilla_lagback: false,
            server_watchdog: false,
            ..off()
        });
        assert!(!core::vanilla_lagback() && !core::watchdog());
        super::install(off());
    });
}
