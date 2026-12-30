//! Async's parallel entity ticking, on Horizon's mob loop (`creatures/borrowed_tick.rs`).
//!
//! At the start of a pass, [`Game::async_mobs_ahead`] picks the mobs that may take their turn on
//! a helper (Async's `TickingPolicy` plus the cases below) and runs each turn ahead on a copy of
//! the mob, against the pass's tick-start view of the others, on scoped threads. The serial loop
//! then goes through every mob as before: where the copy is ready and still valid,
//! [`Ahead::take`] hands it over and [`Ahead::install`] swaps it in at the very place the turn
//! would have run, after every check the loop makes on the untouched original. All the loop's
//! code after a turn (deaths, removal, snapshot, events, guests) runs unchanged on the result.
//!
//! What that gives up from vanilla, as Async does: a turn ahead sees the other mobs as the tick
//! found them, not as the mobs before it in the list left them; the pushes it gets from earlier
//! mobs land after its turn instead of before; and its level-random rolls come from a stream of
//! its own (`parallel::mob_turn_random`).
//!
//! Why nothing is lost or doubled:
//! - The original stays in the list until its own place in the serial loop. If an earlier turn
//!   writes into it there ([`IMMEDIATE`]: breeding, gaze, retreat, riding, schools, a pufferfish's
//!   sting), the copy is thrown away ([`Ahead::touched`]) and the mob takes its serial turn on
//!   the written original.
//! - Exactly one of the two goes back: the installed copy, or the original. The other is dropped
//!   without being looked at again, and a discarded copy's events go with it.
//! - A turn that panicked on a helper hands its payload to the loop's own panic path, with the
//!   original untouched.
//! - The helpers live inside [`Game::async_mobs_ahead`] (`std::thread::scope`): they only read
//!   what the pass lends them and write only their own copies, and they are joined before it
//!   returns. No lock is held while they run, so no wait can close a cycle.
//!
//! Kept serial, as Async keeps modded entities on the main thread: the types a mod hooks the ticks
//! of ([`Pass::type_hooked`]), mobs carrying a content mod's effect, the synchronized types and
//! mod types not on the compatible list, riders and vehicles, a player's mount, foxes (their meal
//! needs the game), shulkers and mannequins. The whole pass is serial while a mod listens to a
//! hook every turn can call ([`EVERY_TURN_HOOKS`]: mod hooks run only on the server thread, and a
//! turn ahead must never skip one), watches entity sections, during a lingering cloud's doses,
//! and under test seeds. Mods that hook none of these leave the parallel ticking on.
use super::super::Game;
use super::stats::{self, LevelCounts};
use horizon_client::fast_hash::{FxHashMap, FxHashSet};
use horizon_client::join_seq::JoinList;
use horizon_client::mobs::{
    Mob, MobEvent, MobWorld, PlayerView, Seen, Species, Who, WhoLookup, ai::TickProgress,
    player_selection::{PlayerSelection, TickPlayer},
    seen_grid::SeenGrid,
    species_slots::SpeciesSlots,
    spawning::LocalDifficulty,
    village_index::VillageIndex,
};
use std::any::Any;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

/// A turn ahead pays off only when the pass's parallel share is at least this long (Async's
/// `CostModel.MIN_PARALLEL_NANOS`).
const MIN_PARALLEL_NANOS: f64 = 500_000.0;
/// The first guess of one turn's cost, before any pass measured one (Async's seed, 25 µs).
const SEED_NANOS: f64 = 25_000.0;
/// How far one pass moves the estimate (Async's `SMOOTHING`).
const SMOOTHING: f64 = 0.25;
/// A helper's stack: a mob turn runs deep (pathfinding, brains), as on the server thread.
const STACK: usize = 16 << 20;

/// The measured cost of one turn ahead, in nanoseconds (an `f64`'s bits).
static NANOS_PER_TURN: AtomicU64 = AtomicU64::new(SEED_NANOS.to_bits());
/// The game time of the last pass, to count server ticks for `/async stats`.
static LAST_TICK: AtomicU64 = AtomicU64::new(u64::MAX);

fn nanos_per_turn() -> f64 {
    f64::from_bits(NANOS_PER_TURN.load(Ordering::Relaxed))
}

fn fold_cost(turns: usize, nanos: u64) {
    if turns == 0 {
        return;
    }
    let sample = (nanos as f64 / turns as f64).clamp(100.0, 2_000_000.0);
    let now = nanos_per_turn();
    NANOS_PER_TURN.store((now + (sample - now) * SMOOTHING).to_bits(), Ordering::Relaxed);
}

/// The brain events that write another mob during the loop (`mobs::apply_brain_events_slots`);
/// every other event waits until all the mobs have ticked. The ids each one writes.
fn immediate_targets(event: &MobEvent, out: &mut Vec<u32>) {
    match *event {
        MobEvent::BreedTarget { mob, .. }
        | MobEvent::LockGaze { mob, .. }
        | MobEvent::Retreat { mob, .. } => out.push(mob),
        MobEvent::StartRiding { rider, vehicle } => out.extend([rider, vehicle]),
        MobEvent::StartFollowing { fish, leader } => out.extend([fish, leader]),
        MobEvent::SchoolSize { leader, .. } => out.push(leader),
        MobEvent::Breed { partner, .. } => out.push(partner),
        MobEvent::PufferfishSting { target, .. } => out.push(target),
        _ => {}
    }
}

/// The mod hooks any mob's turn can call, whatever its type: upstream's own list of the hooks a
/// turn calls (`horizon-mod-api-gen`'s `MOB_TURN` and `MOB_TURN_QUEUED`), with the ones the loop
/// asks around a turn (despawn, sleeping, the damage table's) and the ones the game's view of a
/// mob only carries when they are listened (`world_view.rs`: taming, breaking blocks, babies,
/// effect ticks). A turn ahead runs without the game's hooks, so while a mod listens to any of
/// these, the whole pass ticks serially: a parallel turn never skips a mod's code.
const EVERY_TURN_HOOKS: &[mod_api::HookId] = &[
    // `MOB_TURN`.
    mod_api::HookId::LivingChangeTarget,
    mod_api::HookId::LivingHeal,
    mod_api::HookId::LivingDeathMessage,
    mod_api::HookId::LivingBreathe,
    mod_api::HookId::LivingDrown,
    mod_api::HookId::LivingFall,
    mod_api::HookId::LivingIncomingDamage,
    mod_api::HookId::LivingDamagePre,
    mod_api::HookId::LivingKnockback,
    mod_api::HookId::FarmlandTrample,
    mod_api::HookId::BlockStepOn,
    mod_api::HookId::StepOn,
    mod_api::HookId::FallOn,
    mod_api::HookId::BounceOn,
    mod_api::HookId::EntityInside,
    mod_api::HookId::Friction,
    mod_api::HookId::BlockSpeedFactor,
    mod_api::HookId::BlockJumpFactor,
    mod_api::HookId::IsLadder,
    mod_api::HookId::MakesOpenTrapdoorAboveClimbable,
    mod_api::HookId::LivingSpeed,
    mod_api::HookId::LivingJumpPower,
    mod_api::HookId::LivingFlyingSpeed,
    mod_api::HookId::FluidFlow,
    mod_api::HookId::SoundType,
    mod_api::HookId::EnderEntityTeleport,
    mod_api::HookId::BlockPathType,
    mod_api::HookId::AdjacentBlockPathType,
    mod_api::HookId::LivingVisibility,
    mod_api::HookId::EndermanAnger,
    mod_api::HookId::CanEntityDestroy,
    mod_api::HookId::EntityMobGriefing,
    // `MOB_TURN_QUEUED`.
    mod_api::HookId::LivingJump,
    mod_api::HookId::LivingJumpVelocity,
    mod_api::HookId::LivingDamagePost,
    // Around the turn, in the loop and the damage table (`native_hooks::shared::DAMAGE_HOOKS`).
    mod_api::HookId::MobDespawn,
    mod_api::HookId::CanContinueSleeping,
    mod_api::HookId::EntityInvulnerabilityCheck,
    mod_api::HookId::LivingUseTotem,
    mod_api::HookId::LivingDeathProtection,
    mod_api::HookId::LivingShieldBlock,
    mod_api::HookId::LivingDeath,
    mod_api::HookId::MobDied,
    mod_api::HookId::LootDrops,
    // What the game's view carries only when listened (`world_view.rs`).
    mod_api::HookId::AnimalTame,
    mod_api::HookId::LivingDestroyBlock,
    mod_api::HookId::BabyEntitySpawn,
    mod_api::HookId::ApplyEffectTick,
];

/// The block hooks a turn asks through a mod's scoped registration (`world_view.rs`).
const EVERY_TURN_SCOPED_HOOKS: &[mod_api::HookId] = &[
    mod_api::HookId::CanEntityDestroy,
    mod_api::HookId::BlockPathType,
    mod_api::HookId::AdjacentBlockPathType,
    mod_api::HookId::IsLadder,
];

/// Whether an installed mod listens to a hook any mob's turn can call, or gives entities parts
/// (`goal_host`): then the pass ticks serially. A mod that hooks none of them (chat, commands,
/// blocks, items) leaves parallel ticking on.
fn mods_hook_every_turn() -> bool {
    if mod_api::__private::mods().is_empty() {
        return false;
    }
    EVERY_TURN_HOOKS
        .iter()
        .any(|&hook| mod_api::__private::listened(hook))
        || EVERY_TURN_SCOPED_HOOKS
            .iter()
            .any(|&hook| mod_api::__private::has_scoped_hook(hook))
        || mod_api::__private::has_entity_parts()
}

/// What the pass lends the turns ahead: the loop's tick-start view and its choices.
pub(in crate::game) struct Pass<'p, 'w> {
    pub mobs: &'p JoinList<Mob>,
    pub snapshot: &'p [Seen],
    pub grid: &'p SeenGrid,
    pub index: &'p FxHashMap<u32, u32>,
    pub villagers: &'p [u32],
    pub village: &'p VillageIndex,
    pub species_slots: &'p SpeciesSlots,
    pub solid: &'p [u32],
    pub base: &'p MobWorld<'w>,
    pub path_changes: &'p [([i32; 3], i64)],
    pub guests: &'p super::super::lan_mobs::GuestViews,
    pub bindings: &'p FxHashMap<u32, u32>,
    pub player_credit:
        &'p std::collections::HashMap<u32, super::super::combat::PlayerCredit>,
    pub blocked: &'p std::collections::HashSet<u32>,
    pub lazy_passengers: &'p std::collections::HashSet<u32>,
    pub ticking: &'p dyn Fn(i32, i32) -> bool,
    pub listed: &'p dyn Fn(i32, i32) -> bool,
    pub nearest: &'p super::super::natural_spawning::NearestPlayers<'p>,
    pub level_id: &'static str,
    pub overworld_clock: i64,
    /// No mod watches entity sections this pass (`TickRound::sections`): the loop then yields to
    /// the game after a mob moves, which a turn ahead can't.
    pub sections_quiet: bool,
    /// Whether a mod hooks this type's own ticks: `EntityTickEvent` for the type
    /// (`TickRound::each`) or a template's `general_entity_tick`. Such a type ticks serially,
    /// as Async keeps modded entities on the main thread; the other types stay parallel.
    pub type_hooked: &'p mut dyn FnMut(&std::sync::Arc<horizon_client::mobs::MobType>) -> bool,
    /// A lingering cloud doses mobs between their turns this pass.
    pub doses_due: bool,
}

/// What the helpers read: the parts of [`Pass`] that may cross threads.
struct Shared<'p, 'w> {
    mobs: &'p JoinList<Mob>,
    snapshot: &'p [Seen],
    grid: &'p SeenGrid,
    index: &'p FxHashMap<u32, u32>,
    villagers: &'p [u32],
    village: &'p VillageIndex,
    species_slots: &'p SpeciesSlots,
    solid: &'p [u32],
    path_changes: &'p [([i32; 3], i64)],
    guests: &'p super::super::lan_mobs::GuestViews,
    host_player: Option<&'p PlayerView>,
    level_id: &'static str,
    world: &'w horizon_client::world::World,
    facts: &'w horizon_client::blocks::BlockFacts,
    registry: &'w horizon_world::registry::BlockRegistry,
    items: Option<&'w horizon_client::items::Items>,
    attributes: &'w std::sync::Arc<horizon_world::attributes::entity::Catalog>,
}

impl<'p, 'w> Shared<'p, 'w> {
    fn of(pass: &Pass<'p, 'w>) -> Self {
        let base = pass.base;
        Self {
            mobs: pass.mobs,
            snapshot: pass.snapshot,
            grid: pass.grid,
            index: pass.index,
            villagers: pass.villagers,
            village: pass.village,
            species_slots: pass.species_slots,
            solid: pass.solid,
            path_changes: pass.path_changes,
            guests: pass.guests,
            host_player: base.player.as_ref(),
            level_id: pass.level_id,
            world: base.world,
            facts: base.facts,
            registry: base.registry,
            items: base.items,
            attributes: base.attributes,
        }
    }
}

/// One turn worked out ahead.
pub(in crate::game) struct Done {
    /// The copy after its turn; `None` for a turn that panicked.
    mob: Option<Mob>,
    events: Vec<MobEvent>,
    kept: bool,
    /// The guest whose view the turn was given, as the loop would choose it.
    conn: Option<u32>,
    /// The player a goal switched the mob to (`Some(None)`: the host).
    switched: Option<Option<u32>>,
    nanos: u64,
    panic: Option<Box<dyn Any + Send>>,
}

/// What a job works out for its mob.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    /// Its whole turn.
    Turn,
    /// Only `checkDespawn`, for a mob in the tick list but past the simulation distance
    /// (`[async] async_spawn`, Async's async despawn).
    Despawn { peaceful: bool },
}

/// One mob's inputs, chosen on the server thread before the helpers start.
struct Job {
    work: Work,
    slot: usize,
    difficulty: LocalDifficulty,
    nearest_player: Option<horizon_core::geometry::Vec3>,
    conn: Option<u32>,
    pinned: bool,
    identity: Option<([i32; 4], u32)>,
}

/// The pass's turns ahead, by mob id, and what the pass reports to `/async stats`.
#[derive(Default)]
pub(in crate::game) struct Ahead {
    done: FxHashMap<u32, Done>,
    /// The despawn checks worked out ahead (`[async] async_spawn`).
    despawns: FxHashMap<u32, Done>,
    /// The originals of the installed copies, freed off the server thread at the pass's end.
    retired: Vec<Mob>,
    level: Option<&'static str>,
    counts: LevelCounts,
    threads: usize,
    /// `(type, parallel, nanos)` of each turn, while a recording runs.
    turns: Vec<(String, bool, u64)>,
    recording: bool,
    scratch: Vec<u32>,
}

impl Ahead {
    /// Whether `id`'s turn was worked out ahead: the loop then leaves its pushes for the pass's
    /// end, where they land on the installed copy.
    pub(in crate::game) fn holds(&self, id: u32) -> bool {
        self.done.contains_key(&id)
    }

    /// `id`'s turn ahead, if the loop is about to run its turn as the helper did: a fresh turn
    /// (not a resumed or retried one) given the same guest's view.
    pub(in crate::game) fn take(
        &mut self,
        id: u32,
        seen_guest: Option<u32>,
        resuming: bool,
        retried: bool,
    ) -> Option<Done> {
        if resuming || retried {
            self.done.remove(&id);
            return None;
        }
        let done = self.done.remove(&id)?;
        (done.conn == seen_guest).then_some(done)
    }

    /// The turns of `events` (one turn's) wrote these mobs before their own turns: their copies
    /// no longer start from what the original is now.
    pub(in crate::game) fn touched(&mut self, events: &[MobEvent]) {
        if self.done.is_empty() && self.despawns.is_empty() {
            return;
        }
        self.scratch.clear();
        for e in events {
            immediate_targets(e, &mut self.scratch);
        }
        for id in self.scratch.drain(..) {
            // The copy goes with its events: nothing of it reaches the level.
            self.done.remove(&id);
            self.despawns.remove(&id);
        }
    }

    /// The loop hands its rows back to the game for a callback (a pause, a rider's retry, a
    /// mod's hook): the game may write any mob there, so no copy made before still starts from
    /// its original. Every mob left takes its serial turn.
    pub(in crate::game) fn forget(&mut self) {
        self.retired
            .extend(self.done.drain().filter_map(|(_, d)| d.mob));
        self.retired
            .extend(self.despawns.drain().filter_map(|(_, d)| d.mob));
    }

    /// The loop's `checkDespawn` of a mob past the simulation distance: the check worked out
    /// ahead, its copy swapped into `m`, or else `check` on `m` itself.
    pub(in crate::game) fn despawn_or(
        &mut self,
        m: &mut Mob,
        check: impl FnOnce(&mut Mob) -> bool,
    ) -> bool {
        match self.despawns.remove(&m.id) {
            Some(Done {
                mob: Some(mut copy),
                kept,
                panic: None,
                ..
            }) => {
                std::mem::swap(m, &mut copy);
                self.retired.push(copy);
                kept
            }
            // A check that panicked ahead runs again here, where its panic is the loop's.
            _ => check(m),
        }
    }

    /// Puts the turn ahead in the loop's place: the copy into `slot`, its events after the
    /// loop's, and its player switch into `bindings`. A panicked turn returns its payload for
    /// the loop's panic path, with `slot` untouched.
    pub(in crate::game) fn install(
        &mut self,
        done: Done,
        slot: &mut Mob,
        events: &mut Vec<MobEvent>,
        bindings: &mut FxHashMap<u32, u32>,
    ) -> std::thread::Result<TickProgress> {
        let Done {
            mob,
            events: mut produced,
            kept,
            switched,
            nanos,
            panic,
            ..
        } = done;
        if let Some(payload) = panic {
            return Err(payload);
        }
        let Some(mut mob) = mob else {
            return Err(Box::new("async: a turn ahead left no mob"));
        };
        std::mem::swap(slot, &mut mob);
        events.append(&mut produced);
        if let Some(to) = switched {
            match to {
                Some(conn) => bindings.insert(slot.id, conn),
                None => bindings.remove(&slot.id),
            };
        }
        if self.recording {
            self.turns.push((slot.kind.id.clone(), true, nanos));
        }
        self.counts.parallel += 1;
        if let Some(t) = self.counts.types.get_mut(&slot.kind.id) {
            t.1 += 1;
        }
        self.retired.push(mob);
        Ok(TickProgress::Complete(kept))
    }

    /// A serial turn, timed for `/async stats` while a recording runs.
    pub(in crate::game) fn serial<R>(&mut self, kind: &str, turn: impl FnOnce() -> R) -> R {
        if !self.recording {
            return turn();
        }
        let started = Instant::now();
        let r = turn();
        self.turns
            .push((kind.to_owned(), false, started.elapsed().as_nanos() as u64));
        r
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        if let Some(level) = self.level {
            stats::record_pass(
                level,
                std::mem::take(&mut self.counts),
                self.threads,
                &self.turns,
            );
        }
        // Copies the loop never reached, and the originals of the installed ones: freed on a
        // short-lived thread so a big pass doesn't pay for it on the server thread. Nothing in a
        // mob's drop touches the level, so it may run late.
        let mut free: Vec<Mob> = std::mem::take(&mut self.retired);
        free.extend(self.done.drain().filter_map(|(_, d)| d.mob));
        free.extend(self.despawns.drain().filter_map(|(_, d)| d.mob));
        if free.len() < 64 {
            return;
        }
        let mut slot = Some(free);
        let spawned = std::thread::Builder::new()
            .name("async-free".into())
            .spawn({
                let free = slot.take();
                move || drop(free)
            });
        if spawned.is_err() {
            drop(slot);
        }
    }
}

/// `MobWorld::who_lookup` while the pass runs: the game's mob list is lent to the pass, so the
/// game's own lookup (`Game::who_by_uuid`) answers only the host's player, as this does.
struct HostLookup(Option<[i32; 4]>);
impl WhoLookup for HostLookup {
    fn who_by_uuid(&self, uuid: [i32; 4]) -> Option<Who> {
        (self.0 == Some(uuid)).then_some(Who::Player)
    }
}

/// `base` as a recipe each helper builds its own view from: every field but the hooks into the
/// game, which can't leave the server thread. Named one by one, so that a field upstream adds to
/// `MobWorld` fails to compile here and is decided on purpose.
fn hookless<'w>(base: &MobWorld<'w>) -> impl Fn() -> MobWorld<'w> + Sync + use<'w> {
    let MobWorld {
        mob_maps,
        professions,
        loop_context,
        world,
        registry,
        facts,
        fluid_tables,
        attributes,
        movement,
        climbing,
        collision,
        suffocation,
        data,
        player,
        player_selection: _,
        player_identity,
        controlling_player_movement,
        nearest_player,
        others,
        passenger_objects,
        live_mobs: _,
        dragons,
        armor_stands,
        leash_boats,
        others_grid,
        others_index,
        others_villagers,
        village: _,
        species_slots: _,
        others_solid,
        solid_entities,
        vehicles,
        daylight,
        monsters_burn,
        game_time,
        day_time,
        raining,
        thundering,
        level,
        block_tags,
        entity_tags,
        landing,
        biomes,
        behaviours,
        block_registries,
        enabled_features,
        api_level,
        mob_griefing,
        universal_anger,
        mob_drops,
        pvp,
        max_entity_cramming,
        difficulty,
        dimension_type,
        world_seed,
        sea_level,
        teams,
        items,
        lid_openers,
        mod_effects: _,
        mob_hooks: _,
        goal_host: _,
        asks_animal_tame,
        asks_living_destroy_block,
        asks_baby_spawn,
        asks_is_ladder,
        who_lookup: _,
        foreign: _,
        border,
        compact_tickets,
        section_writer: _,
    } = base.clone();
    move || MobWorld {
        mob_maps,
        professions,
        loop_context,
        world,
        registry,
        facts,
        fluid_tables,
        attributes,
        movement,
        climbing,
        collision,
        suffocation,
        data,
        player: player.clone(),
        player_selection: None,
        player_identity,
        controlling_player_movement,
        nearest_player,
        others,
        passenger_objects,
        live_mobs: None,
        dragons: dragons.clone(),
        armor_stands,
        leash_boats,
        others_grid,
        others_index,
        others_villagers,
        village: None,
        species_slots: None,
        others_solid,
        solid_entities,
        vehicles,
        daylight,
        monsters_burn,
        game_time,
        day_time,
        raining,
        thundering,
        level,
        block_tags,
        entity_tags,
        landing,
        biomes,
        behaviours,
        block_registries,
        enabled_features,
        api_level,
        mob_griefing,
        universal_anger,
        mob_drops,
        pvp,
        max_entity_cramming,
        difficulty,
        dimension_type,
        world_seed,
        sea_level,
        teams: std::sync::Arc::clone(&teams),
        items,
        lid_openers,
        mod_effects: None,
        mob_hooks: None,
        goal_host: None,
        asks_animal_tame,
        asks_living_destroy_block,
        asks_baby_spawn,
        asks_is_ladder,
        who_lookup: None,
        foreign: None,
        border,
        compact_tickets: compact_tickets.clone(),
        section_writer: None,
    }
}

impl Game<'_> {
    /// The pass's turns ahead (module docs). Returns an empty [`Ahead`] when Async is off or the
    /// pass has nothing worth sharing; the loop then runs exactly as upstream's.
    pub(in crate::game) fn async_mobs_ahead(&self, mut pass: Pass<'_, '_>) -> Ahead {
        // `/async stats` counts server ticks by the game time the passes see.
        let tick = pass.base.game_time as u64;
        if LAST_TICK.swap(tick, Ordering::Relaxed) != tick {
            stats::server_tick();
        }
        let mut ahead = Ahead::default();
        if !super::enabled() {
            return ahead;
        }
        ahead.level = Some(pass.level_id);
        ahead.recording = stats::recording();
        let settings = super::settings();
        let mut counts = LevelCounts {
            mobs: pass.mobs.len() as u32,
            ..LevelCounts::default()
        };
        for m in pass.mobs.iter() {
            counts.types.entry(m.kind.id.clone()).or_default().0 += 1;
        }
        ahead.counts = counts;
        let threads = super::threads();
        if threads < 2
            || !pass.sections_quiet
            || pass.doses_due
            || mods_hook_every_turn()
            || horizon_client::random_source::repeating_per_thread()
        {
            return ahead;
        }
        let host_uuid = if self.player.is_some() {
            self.level.player_uuid
        } else {
            None
        };
        let jobs = self.ahead_jobs(&mut pass, &settings);
        let turns = jobs.iter().filter(|j| j.work == Work::Turn).count();
        // Despawn checks are cheap: they share out only along with the turns.
        if turns < 2 || turns as f64 * nanos_per_turn() < MIN_PARALLEL_NANOS {
            return ahead;
        }
        let players = selection_players(self, &pass);
        let rebuild = hookless(pass.base);
        let shared = Shared::of(&pass);
        let (done, nanos) = run_jobs(&shared, &rebuild, &jobs, threads, host_uuid, &players);
        fold_cost(turns, nanos);
        ahead.threads = threads;
        for (id, (work, d)) in done {
            match work {
                Work::Turn => ahead.done.insert(id, d),
                Work::Despawn { .. } => ahead.despawns.insert(id, d),
            };
        }
        ahead
    }

    /// The mobs whose turn may run ahead, with what the loop would give each turn.
    fn ahead_jobs(
        &self,
        pass: &mut Pass<'_, '_>,
        settings: &horizon_server_files::async_tick::AsyncTick,
    ) -> Vec<Job> {
        let base = pass.base;
        let mut jobs = Vec::new();
        let mut difficulty_by_chunk: FxHashMap<(i32, i32), LocalDifficulty> =
            FxHashMap::default();
        let mut moon_by_biome: Vec<(u16, Option<f32>)> = Vec::new();
        for (slot, m) in pass.mobs.iter().enumerate() {
            if m.removed
                || pass.blocked.contains(&m.id)
                || pass.lazy_passengers.contains(&m.id)
                || m.extra.mount.is_some()
                || m.rider.is_some()
                || m.extra.rider.is_some()
                || matches!(
                    m.species(),
                    Species::Fox | Species::Shulker | Species::Mannequin
                )
                || horizon_client::mobs::equine::controlled(m)
                || super::ticks_serially(settings, &m.kind.id)
                // A content mod's effect ticks through the mods, on the server thread only.
                || m
                    .extra
                    .effects
                    .iter()
                    .any(|e| horizon_client_core::potions::is_mod_effect(e.id))
                || (pass.type_hooked)(&m.kind)
            {
                continue;
            }
            let (bx, bz) = (m.position.x.floor() as i32, m.position.z.floor() as i32);
            if !base.world.loaded(bx, bz) || !(pass.listed)(bx, bz) {
                continue;
            }
            if !(pass.ticking)(bx, bz) {
                // In the tick list but past the simulation distance: the loop only checks
                // despawning (#20587), which Async's async spawn shares out too.
                if settings.async_spawn {
                    let peaceful = self.world.health_rules.difficulty
                        == horizon_world::food::Difficulty::Peaceful;
                    jobs.push(Job {
                        work: Work::Despawn { peaceful },
                        slot,
                        difficulty: base.difficulty,
                        nearest_player: pass
                            .nearest
                            .nearest(m.position.x, m.position.y, m.position.z)
                            .map(|p| p.position),
                        conn: None,
                        pinned: false,
                        identity: None,
                    });
                }
                continue;
            }
            // The guest whose view the loop lends this mob (`lan_mobs::player_for`).
            let (conn, pinned) = if pass.guests.is_empty() && pass.bindings.is_empty() {
                (None, false)
            } else {
                super::super::lan_mobs::player_for(
                    m,
                    base.player.as_ref(),
                    pass.guests,
                    pass.bindings.get(&m.id).copied(),
                )
            };
            let identity = match conn {
                None => base.player_identity,
                Some(conn) => self.guest_identity(conn),
            };
            // `getCurrentDifficultyAt`, once per chunk as the loop caches it.
            let chunk_key = (bx >> 4, bz >> 4);
            let difficulty = *difficulty_by_chunk.entry(chunk_key).or_insert_with(|| {
                let at = [m.position.x, m.position.y, m.position.z];
                let by = m.position.y.floor() as i32;
                let biome = self
                    .world
                    .chunks
                    .get(&chunk_key)
                    .map(|chunk| chunk.biome(bx, by, bz));
                let moon = biome.and_then(|biome| {
                    match moon_by_biome.iter().find(|(id, _)| *id == biome) {
                        Some((_, moon)) => *moon,
                        None => {
                            let moon = self.moon_brightness_at(&self.world, self.dim, at);
                            moon_by_biome.push((biome, moon));
                            moon
                        }
                    }
                });
                super::super::creatures::local_difficulty_in(
                    &self.world,
                    self.dimension_type(),
                    at,
                    pass.overworld_clock,
                    moon,
                )
            });
            let nearest_player = pass
                .nearest
                .nearest(m.position.x, m.position.y, m.position.z)
                .map(|p| p.position);
            jobs.push(Job {
                work: Work::Turn,
                slot,
                difficulty,
                nearest_player,
                conn,
                pinned,
                identity,
            });
        }
        jobs
    }
}

/// The players a mob's goals may switch to, when the loop builds a selection (two players or
/// more, `borrowed_tick.rs`), with the players' kill credits.
fn selection_players(game: &Game<'_>, pass: &Pass<'_, '_>) -> Option<(Vec<TickPlayer>, Vec<(u32, u32)>)> {
    let base = pass.base;
    let mut players = Vec::new();
    if let (Some(view), Some((_, entity_id))) = (&base.player, base.player_identity) {
        players.push(TickPlayer {
            entity_id,
            connection: None,
            view: view.clone(),
        });
    }
    for (conn, view) in pass.guests.iter() {
        if let Some((_, entity_id)) = game.guest_identity(*conn) {
            players.push(TickPlayer {
                entity_id,
                connection: Some(*conn),
                view: view.clone(),
            });
        }
    }
    if players.len() < 2 {
        return None;
    }
    let credits = pass
        .player_credit
        .iter()
        .filter_map(|(&victim, credit)| {
            let uuid = horizon_client::lan::playerdata::uuid_ints(credit.0);
            players
                .iter()
                .find(|p| p.view.uuid == uuid)
                .map(|p| (victim, p.entity_id))
        })
        .collect();
    Some((players, credits))
}

/// Every job's turn on `threads` threads, this one included: each takes the next job from a
/// shared counter until none is left, so a slow turn holds up no other.
fn run_jobs<'w>(
    pass: &Shared<'_, 'w>,
    rebuild: &(impl Fn() -> MobWorld<'w> + Sync),
    jobs: &[Job],
    threads: usize,
    host_uuid: Option<[i32; 4]>,
    players: &Option<(Vec<TickPlayer>, Vec<(u32, u32)>)>,
) -> (FxHashMap<u32, (Work, Done)>, u64) {
    let next = AtomicUsize::new(0);
    let level = horizon_client::block_contact::current_level();
    let tnt = horizon_client::mobs::sulfur_cube::tnt_explodes();
    let lookup = HostLookup(host_uuid);
    let work = || {
        horizon_client::mobs::sulfur_cube::set_tnt_explodes(tnt);
        horizon_client::block_contact::in_level(level, || {
            let selection = players.as_ref().and_then(|(players, credits)| {
                PlayerSelection::new(players.clone(), None).map(|s| s.with_credits(credits.clone()))
            });
            let mut out = Vec::new();
            let mut nanos = 0u64;
            loop {
                let k = next.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(k) else { break };
                let started = Instant::now();
                let done = match job.work {
                    Work::Turn => turn_ahead(pass, job, rebuild, &lookup, selection.as_ref()),
                    Work::Despawn { peaceful } => despawn_ahead(pass, job, rebuild, peaceful),
                };
                let spent = started.elapsed().as_nanos() as u64;
                if job.work == Work::Turn {
                    nanos += spent;
                }
                out.push((
                    pass.mobs[job.slot].id,
                    (job.work, Done { nanos: spent, ..done }),
                ));
            }
            (out, nanos)
        })
    };
    let mut results = Vec::with_capacity(threads);
    std::thread::scope(|s| {
        let helpers: Vec<_> = (1..threads)
            .filter_map(|i| {
                std::thread::Builder::new()
                    .name(format!("async-tick-{i}"))
                    .stack_size(STACK)
                    .spawn_scoped(s, || {
                        // Listed for the watchdog's hang report while it works.
                        let _watch = super::watch_helper();
                        work()
                    })
                    .ok()
            })
            .collect();
        results.push(work());
        for h in helpers {
            // A helper that died outside a turn (its turns are each caught) leaves its claimed
            // jobs without a result: those mobs take their serial turn.
            if let Ok(r) = h.join() {
                results.push(r);
            }
        }
    });
    let mut done = FxHashMap::default();
    let mut nanos = 0;
    for (out, spent) in results {
        nanos += spent;
        done.extend(out);
    }
    (done, nanos)
}

/// One mob's turn ahead, on a copy, as the loop would run it (`borrowed_tick.rs`): the
/// equipment's tick, the block changes, the lent player, then `Mob::tick`.
fn turn_ahead<'w>(
    pass: &Shared<'_, 'w>,
    job: &Job,
    rebuild: &(impl Fn() -> MobWorld<'w> + Sync),
    lookup: &HostLookup,
    selection: Option<&PlayerSelection>,
) -> Done {
    let original = &pass.mobs[job.slot];
    let mut events = Vec::new();
    let mut switched = None;
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut m = original.clone();
        super::super::inventory_tick::equipment_inventory_tick(
            pass.world,
            pass.facts,
            pass.level_id,
            &mut m.extra.equipment,
        );
        let mut w = rebuild();
        w.others = pass.snapshot;
        w.others_grid = Some(pass.grid);
        w.others_index = Some(pass.index);
        w.others_villagers = Some(pass.villagers);
        w.village = Some(pass.village);
        w.species_slots = Some(pass.species_slots);
        w.others_solid = Some(pass.solid);
        w.difficulty = job.difficulty;
        w.nearest_player = job.nearest_player;
        w.player = match job.conn {
            None => pass.host_player.cloned(),
            Some(conn) => pass
                .guests
                .iter()
                .find(|g| g.0 == conn)
                .map(|g| g.1.clone()),
        };
        w.player_identity = job.identity;
        w.who_lookup = Some(lookup);
        let tick_selection = match (selection, job.identity) {
            (Some(selection), Some((_, entity_id))) if selection.reset(entity_id, job.pinned) => {
                Some(selection)
            }
            _ => None,
        };
        w.player_selection = tick_selection;
        horizon_client::mobs::blocks_changed(&mut m, &w, pass.path_changes);
        if let (Some(conn), Some(view)) = (job.conn, &w.player) {
            m.ai.guest_identity = Some((conn, view.uuid));
        }
        let mut random = horizon_core::random::LevelRandom::for_level(
            horizon_client::parallel::mob_turn_random(m.id, w.game_time),
        );
        let mut attachments = horizon_mod_runtime::attachments::Attachments::default();
        let mut attachment_syncs = FxHashSet::default();
        let mut level = horizon_client::health::DamageLevel::hookless(
            pass.world,
            pass.registry,
            pass.items,
            &mut random,
            &mut attachments,
            &mut attachment_syncs,
        )
        .with_attributes(pass.attributes);
        let kept = m.tick(&w, &mut level, &mut events);
        if let Some(selection) = tick_selection
            && selection.has_switched()
            && let Some(player) = selection.selected()
        {
            switched = Some(player.connection);
        }
        (m, kept)
    }));
    match run {
        Ok((mob, kept)) => Done {
            mob: Some(mob),
            events,
            kept,
            conn: job.conn,
            switched,
            nanos: 0,
            panic: None,
        },
        Err(payload) => Done {
            // Never installed: the loop takes its panic path and keeps the original.
            mob: None,
            events: Vec::new(),
            kept: true,
            conn: job.conn,
            switched: None,
            nanos: 0,
            panic: Some(payload),
        },
    }
}

/// One mob's `checkDespawn` ahead, on a copy, against the pass's base view as the loop gives it.
fn despawn_ahead<'w>(
    pass: &Shared<'_, 'w>,
    job: &Job,
    rebuild: &(impl Fn() -> MobWorld<'w> + Sync),
    peaceful: bool,
) -> Done {
    let original = &pass.mobs[job.slot];
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut m = original.clone();
        let w = rebuild();
        let kept = horizon_client::mobs::ai::despawn_check(&mut m, &w, job.nearest_player, peaceful);
        (m, kept)
    }));
    let (mob, kept, panic) = match run {
        Ok((m, kept)) => (Some(m), kept, None),
        Err(payload) => (None, true, Some(payload)),
    };
    Done {
        mob,
        events: Vec::new(),
        kept,
        conn: None,
        switched: None,
        nanos: 0,
        panic,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cost_estimate_moves_a_quarter_of_the_way() {
        NANOS_PER_TURN.store(SEED_NANOS.to_bits(), Ordering::Relaxed);
        fold_cost(10, 10 * 125_000);
        assert!((nanos_per_turn() - 50_000.0).abs() < 1e-6);
        fold_cost(0, 0);
        assert!((nanos_per_turn() - 50_000.0).abs() < 1e-6);
    }
}
