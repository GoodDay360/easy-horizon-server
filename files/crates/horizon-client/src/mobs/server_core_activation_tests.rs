//! The activation range's decisions, against ServerCore's rules worked out by hand: a far mob ticks
//! one tick in `tick_interval`, a near one every tick, one that leaves the range keeps ticking until
//! its last activation runs out, and what never goes inactive never does.
use super::*;
use horizon_core::geometry::Vec3;
use std::sync::Arc;

/// The settings and states are the process's: one test at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn mob(id: u32, kind_id: &str, species: Species, category: &str, at: Vec3) -> Mob {
    let mut kind = crate::mobs::sensor_scan_tests::kind();
    let def = Arc::make_mut(&mut kind);
    def.id = kind_id.into();
    def.species = species;
    def.category = category.into();
    let mut m = Mob::new(id, kind, at, 0.0);
    m.on_ground = true;
    // Past the first 10 seconds a new entity always ticks.
    m.age = 1000;
    m
}

fn cow(id: u32, at: Vec3) -> Mob {
    mob(id, "minecraft:cow", Species::Cow, "creature", at)
}

fn player(at: Vec3) -> Activator {
    Activator {
        position: [at.x, at.y, at.z],
        bounds: Aabb::new(
            Vec3::new(at.x - 0.3, at.y, at.z - 0.3),
            Vec3::new(at.x + 0.3, at.y + 1.8, at.z + 0.3),
        ),
    }
}

fn settings(change: impl FnOnce(&mut config::ActivationRange)) -> Settings {
    let mut c = config::ActivationRange::default();
    change(&mut c);
    Settings::from_config(&c)
}

/// Whether `m` ticks in each of `passes` passes with these players.
fn ticks(m: &Mob, players: &[Activator], passes: usize) -> Vec<bool> {
    let never = |_: &Mob| false;
    let cx = PassContext {
        players,
        view_distance: 10,
        game_time: 1000,
        must_tick: &never,
    };
    (0..passes)
        .map(|_| !pass([m], &cx).contains(&m.id))
        .collect()
}

fn count(ticks: &[bool]) -> usize {
    ticks.iter().filter(|t| **t).count()
}

#[test]
fn off_nothing_skips_a_tick() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    install(None);
    let far = cow(1, Vec3::new(500.5, 64.0, 0.5));
    assert!(
        ticks(&far, &[player(Vec3::new(0.5, 64.0, 0.5))], 50)
            .iter()
            .all(|t| *t)
    );
}

#[test]
fn a_far_cow_ticks_once_every_tick_interval() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    install(Some(settings(|_| {})));
    // The animal type: 16 blocks, a full tick every 20, a wake-up every 60 s (not reached here).
    let far = cow(2, Vec3::new(40.5, 64.0, 0.5));
    let seen = ticks(&far, &[player(Vec3::new(0.5, 64.0, 0.5))], 100);
    // Passes 1, 21, 41, 61 and 81: the inactive ticks counted 0, 20, 40, 60 and 80.
    let expected: Vec<bool> = (0..100).map(|k| k % 20 == 0).collect();
    assert_eq!(seen, expected);
    install(None);
}

#[test]
fn a_cow_within_its_range_ticks_every_tick() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    install(Some(settings(|_| {})));
    let near = cow(3, Vec3::new(15.5, 64.0, -15.5));
    assert_eq!(
        count(&ticks(&near, &[player(Vec3::new(0.5, 64.0, 0.5))], 60)),
        60
    );
    install(None);
}

#[test]
fn the_vertical_range_counts_only_when_it_is_on() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let above = cow(4, Vec3::new(4.5, 104.0, 0.5));
    let at = [player(Vec3::new(0.5, 64.0, 0.5))];
    install(Some(settings(|c| c.use_vertical_range = true)));
    assert_eq!(count(&ticks(&above, &at, 40)), 2);
    install(Some(settings(|c| c.use_vertical_range = false)));
    assert_eq!(count(&ticks(&above, &at, 40)), 40);
    install(None);
}

#[test]
fn a_zombie_far_above_stays_active_but_not_far_below() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    install(Some(settings(|c| c.use_vertical_range = true)));
    // The zombie type has `extra_height_up` and not `extra_height_down`.
    let at = [player(Vec3::new(0.5, 64.0, 0.5))];
    let up = mob(
        5,
        "minecraft:zombie",
        Species::Zombie,
        "monster",
        Vec3::new(2.5, 120.0, 0.5),
    );
    let down = mob(
        6,
        "minecraft:zombie",
        Species::Zombie,
        "monster",
        Vec3::new(2.5, 10.0, 0.5),
    );
    assert_eq!(count(&ticks(&up, &at, 40)), 40);
    assert_eq!(count(&ticks(&down, &at, 40)), 2);
    install(None);
}

#[test]
fn a_cow_that_walks_away_ticks_until_its_activation_runs_out() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    install(Some(settings(|_| {})));
    let at = [player(Vec3::new(0.5, 64.0, 0.5))];
    let mut m = cow(7, Vec3::new(5.5, 64.0, 0.5));
    // Activated now: 19 ticks ahead.
    assert_eq!(ticks(&m, &at, 1), [true]);
    m.position = Vec3::new(60.5, 64.0, 0.5);
    let seen = ticks(&m, &at, 25);
    // 19 more active passes, then the first inactive tick (counted 0) is an interval tick.
    let mut expected = vec![true; 20];
    expected.extend([false; 5]);
    assert_eq!(seen, expected);
    install(None);
}

#[test]
fn what_never_goes_inactive_ticks_however_far() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    install(Some(settings(|_| {})));
    let at = [player(Vec3::new(0.5, 64.0, 0.5))];
    let far = Vec3::new(300.5, 64.0, 0.5);
    let warden = mob(10, "minecraft:warden", Species::Warden, "monster", far);
    let wither = mob(11, "minecraft:wither", Species::Wither, "monster", far);
    let mut baby = cow(12, far);
    baby.extra.age = -24000;
    let mut burning = cow(13, far);
    burning.fire_ticks = 100;
    let mut hurt = cow(14, far);
    hurt.hurt_time = 10;
    let mut new = cow(15, far);
    new.age = 20;
    let mut swimming = cow(16, far);
    swimming.fluids.in_water = true;
    for m in [&warden, &wither, &baby, &burning, &hurt, &new, &swimming] {
        assert_eq!(count(&ticks(m, &at, 30)), 30, "{}", m.kind.id);
    }
    install(None);
}

#[test]
fn a_mob_the_game_must_tick_ticks() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    install(Some(settings(|_| {})));
    let far = cow(20, Vec3::new(300.5, 64.0, 0.5));
    let always = |m: &Mob| m.id == 20;
    let cx = PassContext {
        players: &[],
        view_distance: 10,
        game_time: 0,
        must_tick: &always,
    };
    for _ in 0..30 {
        assert!(pass([&far], &cx).is_empty());
    }
    install(None);
}

#[test]
fn a_wakeup_keeps_a_far_mob_awake_for_five_seconds() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    // Wake up every second: at the 20th inactive tick it has been inactive 21 ticks.
    install(Some(settings(|c| {
        c.custom_activation_types.clear();
        c.default_activation_type.wakeup_interval = 1;
    })));
    let far = cow(21, Vec3::new(300.5, 64.0, 0.5));
    let seen = ticks(&far, &[], 130);
    // Pass 1 ticks (interval), passes 2..=20 skip, pass 21 wakes it for 100 more ticks (to pass
    // 121), and pass 122, its first inactive tick again, is an interval tick.
    let mut expected = vec![true];
    expected.extend([false; 19]);
    expected.extend([true; 102]);
    expected.extend([false; 8]);
    assert_eq!(seen, expected);
    install(None);
}

#[test]
fn an_excluded_matcher_keeps_its_mobs_ticking() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    install(Some(settings(|c| {
        c.excluded_entity_types = vec!["minecraft:co*".into()]
    })));
    let far = cow(22, Vec3::new(300.5, 64.0, 0.5));
    assert_eq!(count(&ticks(&far, &[], 40)), 40);
    install(None);
}

#[test]
fn a_skipped_tick_keeps_the_idle_time_and_the_timers_going() {
    let mut chicken = mob(
        30,
        "minecraft:chicken",
        Species::Chicken,
        "creature",
        Vec3::new(0.5, 64.0, 0.5),
    );
    chicken.extra.age = 3;
    chicken.extra.egg_time = 2;
    chicken.ai.no_action_time = 10;
    for _ in 0..3 {
        inactive_tick(&mut chicken);
    }
    assert_eq!(chicken.ai.no_action_time, 13);
    assert_eq!(chicken.extra.age, 0);
    // The egg is laid by its next full tick, never by a skipped one.
    assert_eq!(chicken.extra.egg_time, 1);
}

#[test]
fn the_typeof_classes_follow_the_vanilla_classes() {
    let at = Vec3::new(0.5, 64.0, 0.5);
    let villager = mob(40, "minecraft:villager", Species::Villager, "misc", at);
    let squid = mob(41, "minecraft:squid", Species::Squid, "water_creature", at);
    let hoglin = mob(42, "minecraft:hoglin", Species::Hoglin, "monster", at);
    let allay = mob(43, "minecraft:allay", Species::Allay, "creature", at);
    let pillager = mob(44, "minecraft:pillager", Species::Pillager, "monster", at);
    assert!(is_class(&villager, "villager") && is_class(&villager, "animal"));
    assert!(is_class(&squid, "water_animal") && !is_class(&squid, "animal"));
    assert!(is_class(&hoglin, "animal") && is_class(&hoglin, "monster"));
    assert!(!is_class(&allay, "animal") && is_class(&allay, "mob"));
    assert!(is_class(&pillager, "raider") && is_class(&pillager, "monster"));
}
