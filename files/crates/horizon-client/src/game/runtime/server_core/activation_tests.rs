//! The activation range in real mob passes: a cow far from the player ticks one tick in 20, a cow
//! near it and a far baby tick every tick, with the setting off every cow ticks every tick, and with
//! Async ticking mobs in parallel the far cow still skips the same ticks.
//!
//! The settings are the process's, so the cases run in a process of their own (`run_fresh_cases`),
//! where no other test's mobs can see them.
use crate::game::native_entity_refs::tests::{run_fresh_cases, with_game};
use horizon_client::mobs::Mob;
use horizon_client::mobs::server_core_activation as activation;
use horizon_core::geometry::Vec3;

const NEAR: u32 = 1;
const FAR: u32 = 2;
const FAR_BABY: u32 = 3;

fn place_cows(game: &mut crate::game::Game<'_>) {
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
    for x in -32..48 {
        for z in -32..48 {
            game.world.set(x, 63, z, stone).unwrap();
        }
    }
    game.mobs.clear();
    game.player = Some(
        horizon_client::motion::PlayerMotion::new(game.motion, Vec3::new(0.5, 64.0, 0.5)).unwrap(),
    );
    game.tickets.update(None);
    let kind = game.res.mob_types().get("minecraft:cow").unwrap().clone();
    for (id, at) in [
        (NEAR, Vec3::new(4.5, 64.0, 0.5)),
        (FAR, Vec3::new(40.5, 64.0, 0.5)),
        (FAR_BABY, Vec3::new(40.5, 64.0, 8.5)),
    ] {
        let mut mob = Mob::new(id, kind.clone(), at, 0.0);
        mob.persistent = true;
        mob.on_ground = true;
        // Past the first 10 seconds, when every new mob ticks.
        mob.age = 1000;
        if id == FAR_BABY {
            mob.extra.age = -24000;
        }
        game.mobs.push(mob);
    }
}

/// How many of `passes` mob passes each cow ticked in (its tick count grows by one a tick), after
/// `WARM_UP` passes. A cow placed in the air of its block is not on the ground after its first tick
/// (vanilla's), and ServerCore keeps a mob that isn't on the ground awake for 100 ticks: the warm-up
/// lets that pass, so the count is the one of a cow standing still far away.
fn ticked(game: &mut crate::game::Game<'_>, passes: u32) -> [u32; 3] {
    const WARM_UP: u32 = 150;
    place_cows(game);
    let age = |game: &crate::game::Game<'_>, id: u32| {
        game.mobs
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.age)
            .unwrap()
    };
    let mut ages = [[0; 3]; 2];
    for (k, run) in [WARM_UP, passes].into_iter().enumerate() {
        for _ in 0..run {
            game.world.game_time += 1;
            game.tick_mobs().unwrap();
        }
        ages[k] = [NEAR, FAR, FAR_BABY].map(|id| age(game, id));
    }
    [0, 1, 2].map(|i| ages[1][i] - ages[0][i])
}

#[test]
#[ignore = "daily"]
fn a_far_cow_skips_its_ticks_serially_and_with_async() {
    if run_fresh_cases(
        "game::server_core::activation_tests::a_far_cow_skips_its_ticks_serially_and_with_async",
        "HORIZON_SERVER_CORE_ACTIVATION_TEST_CHILD",
        &["run"],
    ) {
        return;
    }
    const PASSES: u32 = 100;
    with_game(|game| {
        crate::game::async_tick::set_for_test(false, false);
        activation::install(None);
        assert_eq!(
            ticked(game, PASSES),
            [PASSES; 3],
            "off: every cow ticks every tick"
        );

        let settings = horizon_server_files::server_core::ActivationRange::default();
        activation::install(Some(activation::Settings::from_config(&settings)));
        // The animal type: 16 blocks, a full tick every 20 ticks while inactive.
        assert_eq!(
            ticked(game, PASSES),
            [PASSES, PASSES / 20, PASSES],
            "on: the far adult ticks one tick in 20, the near cow and the far baby every tick"
        );

        crate::game::async_tick::set_for_test(true, true);
        activation::install(Some(activation::Settings::from_config(&settings)));
        assert_eq!(
            ticked(game, PASSES),
            [PASSES, PASSES / 20, PASSES],
            "with Async in parallel: the same ticks skipped"
        );
        crate::game::async_tick::set_for_test(false, false);
        activation::install(None);
    });
}
