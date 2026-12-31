//! Async's parallel entity ticking, on Horizon's mob loop (`creatures/borrowed_tick.rs`), the way the
//! Java mod does it: no copies. At the start of a level's mob pass, [`Game::async_mobs_ahead`] picks
//! the mobs that may take their turn on a helper (Async's `TickingPolicy` plus the cases below) and
//! runs each one's turn **in place**, on the real mob, on the game's persistent `tick-helper` pool,
//! the server thread taking parts too. Each turn reads the other mobs from the pass's tick-start
//! view (`Seen` snapshot, grid, index), never the live list, and writes only its own mob and its own
//! event list, so the turns can't race. The serial loop then goes through every mob as before; at a
//! mob ticked ahead, [`Ahead::take`] hands it the turn's result and [`Ahead::install`] adds its events
//! where the turn would have produced them, and all the loop's code after a turn (deaths, removal,
//! snapshot, events, guests) runs unchanged.
//!
//! What that gives up from vanilla, as Async does: a turn sees the other mobs as the tick found them,
//! not as the mobs before it in the list left them; the pushes it gets from earlier mobs land after
//! its turn; an earlier mob's write into it (breeding, riding, a school) lands after its turn too; its
//! level-random rolls come from a stream of its own (`parallel::mob_turn_random`).
//!
//! Why nothing is lost, doubled or corrupted:
//! - A mob takes exactly one turn a pass: the loop never runs the turn of a mob ticked ahead
//!   ([`Ahead::take`] always hands its result over, [`Ahead::forget`] keeps them), and checks it
//!   against where it stood at the pass's start ([`Ahead::held_at`]), as when it hadn't moved yet.
//! - A turn that panicked on a helper hands its payload to the loop's own panic path, as a serial
//!   turn's panic would, with the mob as the turn left it.
//! - The helpers only work inside [`Game::async_mobs_ahead`]: the pool's scope joins every part
//!   before it returns, so saves, shutdown and player data writes never meet a turn in progress. No
//!   lock is held while they run.
//!
//! Mods: mod code only ever runs on the server thread. Every generated dispatch goes through the mod
//! API's relay slot, which this file fills with `horizon_threads::relay::call_on_owner`: a hook a
//! helper's mob reaches is handed to the server thread, run there, and answered, while the helper
//! waits; the server thread serves those calls between its own parts of the pass
//! (`parallel::par_chunks_mut_relayed`). The calls see what a serial turn's would: the hits lend the
//! game's own damage hooks, the world epoch, the entity attachments and the block registries, and a
//! hook run for a helper gets the level's real attachments swapped in for the call ([`OwnerState`]);
//! the AI's `MobHooks` answers and the mob effect ticks come from the game itself
//! ([`ProxyMobHooks`], [`ProxyModEffects`]), and so do the goal host a mod's entity parts and event
//! views read, the despawn event before a turn, and the block contacts' level (`owner_calls.rs`).
//! A block part's gate and dispatch reach the server thread on their own: the helpers borrow the
//! server thread's block state index for the pass, and ask it which parts listen
//! (`horizon_gameplay::api_values::block_state::easy`). A pass stays serial only while a mod
//! listens to `living_breathe` ([`SERIAL_HOOKS`]).
//! Kept serial as well, as Async keeps them on the main thread: the synchronized types and mod types
//! not on the compatible list, riders and vehicles, a player's mount, foxes (their meal needs the
//! game), shulkers and mannequins; and whole passes while a mod watches entity sections, during a
//! lingering cloud's doses, and under test seeds.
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
use horizon_client::health::{DamageHooks, DamageLevel};
use horizon_mod_runtime::attachments::{Attachments, Holder};
use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// A turn ahead pays off only when the pass's parallel share is at least this long (Async's
/// `CostModel.MIN_PARALLEL_NANOS`).
const MIN_PARALLEL_NANOS: f64 = 500_000.0;
/// The first guess of one turn's cost, before any pass measured one (Async's seed, 25 µs).
const SEED_NANOS: f64 = 25_000.0;
/// How far one pass moves the estimate (Async's `SMOOTHING`).
const SMOOTHING: f64 = 0.25;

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

/// The Java mod's task size: a part of the pass's turns takes about this long.
const TARGET_PART_NANOS: f64 = 250_000.0;

/// The hooks a mob's turn can reach that can't be answered while other turns run, each with its
/// name for `/async stats`: while a mod listens to one, the pass is serial. Upstream's own list of
/// the hooks a turn reaches is `MOB_TURN` (and `MOB_TURN_QUEUED`) in
/// `horizon-mod-api-gen/src/staged.rs`; every other one is answered on the server thread:
/// - the damage family (`living_incoming_damage`, `_damage_pre`, `_damage_post`, `_knockback`, the
///   invulnerability check, totems, death protection, shields): [`TURN_DAMAGE`];
/// - the hooks a turn asks through the loop context (`living_heal`, `_drown`, `_fall`, `_jump`,
///   `_jump_velocity`, `_jump_power`, `_speed`, `_flying_speed`, `ender_entity_teleport`,
///   `fluid_flow`, `farmland_trample`) and every block part's (`friction`, the speed and jump
///   factors, ladders, sounds, `step_on`, `block_step_on`, `fall_on`, `bounce_on`,
///   `entity_inside`, path types): their dispatch goes through the relay slot, their gates through
///   the borrowed block state index, and the contacts that get the turn's level through
///   `owner_calls::contact_hooks`;
/// - `enderman_anger`, `entity_mob_griefing`, `living_visibility`, `living_change_target`,
///   `can_entity_destroy`: [`ProxyMobHooks`];
/// - a mod effect's own tick, `apply_effect_tick` and `mob_effect_expired`: [`ProxyModEffects`]
///   (a mob carrying a mod effect ticks serially besides);
/// - a mod entity part's goals and behaviors: `owner_calls::ProxyGoalHost`;
/// - `mob_despawn`: `owner_calls::despawn_event`, before the turn, as the loop asks it;
/// - `can_continue_sleeping`: asked before the pass, with the pre-tick events;
/// - what the game fires after the turns, on the server thread (deaths, loot, death messages, and
///   the taming, baby and block-breaking a turn leaves to events).
/// Kept serial: `living_breathe`. Every living mob reaches it each tick, and the game answers it in a
/// transaction over the whole game, mutable, which can't be lent while other turns run.
const SERIAL_HOOKS: &[(mod_api::HookId, &str)] =
    &[(mod_api::HookId::LivingBreathe, "living_breathe")];

/// Why the installed mods keep the whole pass serial, if they do (module docs): a hook in
/// [`SERIAL_HOOKS`] listened, or a native mod's mixin in mob turns (the build's `HORIZON_MOB_TURN`).
fn mods_keep_serial() -> Option<SerialReason> {
    if option_env!("HORIZON_MOB_TURN") == Some("hooked") {
        return Some(SerialReason::MobTurnMixin);
    }
    if mod_api::__private::mods().is_empty() {
        return None;
    }
    if let Some(&(_, name)) = SERIAL_HOOKS
        .iter()
        .find(|&&(hook, _)| mod_api::__private::listened(hook))
    {
        return Some(SerialReason::Hook(name));
    }
    None
}

/// Where generated dispatch runs its listeners: on an Async helper, on the server thread.
fn owner_call(listeners: &mut dyn FnMut()) {
    horizon_threads::relay::call_on_owner(|| listeners());
}

/// What only the server thread holds for the turns' hooks, lent to the hook calls it runs during the
/// pass (`horizon_threads::relay::owner_scope`): the lent level's own attachments and their sync
/// marks, taken out of the loop's level for the pass and put back after it, and the game's damage
/// hooks.
struct OwnerState {
    attachments: Attachments,
    syncs: FxHashSet<Holder>,
    hooks: DamageHooks,
}

/// The game's damage hooks, for a hit's hook run outside [`OwnerState`]'s scope (a hook inside a
/// hook): the same table every pass lends.
static GAME_DAMAGE_HOOKS: std::sync::OnceLock<DamageHooks> = std::sync::OnceLock::new();

/// A hit's hook `call`, with its level, run on the server thread: with the lent level's attachments
/// swapped into the hit's level for the call (and back after, a panic included, so a mod's level data
/// is never lost), and the game's own damage hooks.
pub(super) fn on_owner<R>(level: DamageLevel<'_>, call: impl FnOnce(&DamageHooks, DamageLevel<'_>) -> R) -> R {
    horizon_threads::relay::call_on_owner(move || {
        let mut level = level;
        let mut call = Some(call);
        let swapped = horizon_threads::relay::with_owner_data::<OwnerState, _>(|state| {
            level.swap_attachments(&mut state.attachments, &mut state.syncs);
            let hooks = state.hooks;
            let call = call.take().expect("a hit's hook runs once");
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                call(&hooks, level.reborrow())
            }));
            level.swap_attachments(&mut state.attachments, &mut state.syncs);
            ran
        });
        match swapped {
            Some(Ok(r)) => r,
            Some(Err(payload)) => std::panic::resume_unwind(payload),
            None => {
                let hooks = *GAME_DAMAGE_HOOKS.get().unwrap_or(&DamageHooks::NONE);
                (call.take().expect("a hit's hook runs once"))(&hooks, level.reborrow())
            }
        }
    })
}

/// The damage hooks a turn ahead lends its hits: the game's, each run on the server thread through
/// [`on_owner`] once a mod listens to it (the game's own entry asks the same first, so a hit no mod
/// hears costs no hand-over). `accepted` keeps a hit for the death and loot hooks the game fires
/// after the turns; it calls no mod, so it runs where the hit is.
const TURN_DAMAGE: DamageHooks = DamageHooks {
    invulnerable: Some(|level, hurting, vanilla| {
        if !mod_api::__private::listened(mod_api::HookId::EntityInvulnerabilityCheck) {
            return vanilla;
        }
        on_owner(level, move |h, l| match h.invulnerable {
            Some(hook) => hook(l, hurting, vanilla),
            None => vanilla,
        })
    }),
    incoming: Some(|level, hurting, victim, container| {
        if !mod_api::__private::listened(mod_api::HookId::LivingIncomingDamage) {
            return false;
        }
        on_owner(level, move |h, l| match h.incoming {
            Some(hook) => hook(l, hurting, victim, container),
            None => false,
        })
    }),
    pre: Some(|level, hurting, container| {
        if !mod_api::__private::listened(mod_api::HookId::LivingDamagePre) {
            return;
        }
        on_owner(level, move |h, l| {
            if let Some(hook) = h.pre {
                hook(l, hurting, container);
            }
        })
    }),
    post: Some(|level, hurting, container| {
        if !mod_api::__private::listened(mod_api::HookId::LivingDamagePost) {
            return;
        }
        on_owner(level, move |h, l| {
            if let Some(hook) = h.post {
                hook(l, hurting, container);
            }
        })
    }),
    knockback: Some(|level, pushed, knock| {
        if !mod_api::__private::listened(mod_api::HookId::LivingKnockback) {
            return false;
        }
        on_owner(level, move |h, l| match h.knockback {
            Some(hook) => hook(l, pushed, knock),
            None => false,
        })
    }),
    totem: Some(|level, hurting, off_hand| {
        if !mod_api::__private::listened(mod_api::HookId::LivingUseTotem) {
            return false;
        }
        on_owner(level, move |h, l| match h.totem {
            Some(hook) => hook(l, hurting, off_hand),
            None => false,
        })
    }),
    death_protection: Some(|level, hurting| {
        if !mod_api::__private::listened(mod_api::HookId::LivingDeathProtection) {
            return None;
        }
        on_owner(level, move |h, l| h.death_protection.and_then(|hook| hook(l, hurting)))
    }),
    shield: Some(|level, hurting, damage, blocked, block| {
        if !mod_api::__private::listened(mod_api::HookId::LivingShieldBlock) {
            return;
        }
        on_owner(level, move |h, l| {
            if let Some(hook) = h.shield {
                hook(l, hurting, damage, blocked, block);
            }
        })
    }),
    accepted: Some(|hurting, attack| {
        GAME_DAMAGE_HOOKS
            .get()
            .and_then(|h| h.accepted)
            .and_then(|capture| capture(hurting, attack))
    }),
};

/// The AI's `MobHooks` for a turn ahead: the game's own answers, asked on the server thread (the game
/// isn't shared with the helpers; [`horizon_threads::relay::OwnerOnly`] opens only there).
struct ProxyMobHooks<'a, 'g> {
    game: horizon_threads::relay::OwnerOnly<'a, Game<'g>>,
}

impl horizon_client::mobs::MobHooks for ProxyMobHooks<'_, '_> {
    fn positional_path_type_hooks(&self) -> bool {
        // As the game answers it: whether a part answers either path hook (a pass with one is serial).
        mod_api::__private::has_scoped_hook(mod_api::HookId::BlockPathType)
            || mod_api::__private::has_scoped_hook(mod_api::HookId::AdjacentBlockPathType)
    }
    fn block_path_type(
        &self,
        state: horizon_world::registry::BlockStateId,
        pos: [i32; 3],
    ) -> Option<mod_api::PathType> {
        // Each answer below opens with the game's own first check, where that reads only what every
        // thread sees (`listened`, `has_scoped_hook`, which `block_listens` needs too), so a hook no
        // mod listens to costs no hand-over.
        if !mod_api::__private::has_scoped_hook(mod_api::HookId::BlockPathType) {
            return None;
        }
        horizon_threads::relay::call_on_owner(|| self.game.get().block_path_type(state, pos))
    }
    fn adjacent_block_path_type(
        &self,
        state: horizon_world::registry::BlockStateId,
        pos: [i32; 3],
        path_type: mod_api::PathType,
        default: Option<mod_api::PathType>,
    ) -> Option<mod_api::PathType> {
        if !mod_api::__private::has_scoped_hook(mod_api::HookId::AdjacentBlockPathType) {
            return default;
        }
        horizon_threads::relay::call_on_owner(|| {
            self.game
                .get()
                .adjacent_block_path_type(state, pos, path_type, default)
        })
    }
    fn enderman_anger_suppressed(&self, enderman: u32, player: &PlayerView) -> bool {
        if !mod_api::__private::listened(mod_api::HookId::EndermanAnger) {
            return false;
        }
        horizon_threads::relay::call_on_owner(|| {
            self.game.get().enderman_anger_suppressed(enderman, player)
        })
    }
    fn can_grief(&self, mob: u32, rule: bool) -> bool {
        if !mod_api::__private::listened(mod_api::HookId::EntityMobGriefing) {
            return rule;
        }
        horizon_threads::relay::call_on_owner(|| {
            horizon_client::mobs::MobHooks::can_grief(self.game.get(), mob, rule)
        })
    }
    fn grief_hooked(&self) -> bool {
        if !mod_api::__private::listened(mod_api::HookId::EntityMobGriefing) {
            return false;
        }
        horizon_threads::relay::call_on_owner(|| {
            horizon_client::mobs::MobHooks::grief_hooked(self.game.get())
        })
    }
    fn living_visibility(&self, player: &PlayerView, looking: u32, visibility: f64) -> f64 {
        if !mod_api::__private::listened(mod_api::HookId::LivingVisibility) {
            return visibility;
        }
        horizon_threads::relay::call_on_owner(|| {
            self.game.get().living_visibility(player, looking, visibility)
        })
    }
    fn living_visibility_mob(&self, target: u32, looking: u32, visibility: f64) -> f64 {
        if !mod_api::__private::listened(mod_api::HookId::LivingVisibility) {
            return visibility;
        }
        horizon_threads::relay::call_on_owner(|| {
            self.game.get().living_visibility_mob(target, looking, visibility)
        })
    }
    fn living_change_target(
        &self,
        mob: &mut Mob,
        world: &MobWorld<'_>,
        is_brain: bool,
        target: Option<Who>,
    ) -> horizon_client::mobs::TargetChange {
        if !mod_api::__private::listened(mod_api::HookId::LivingChangeTarget) {
            return horizon_client::mobs::TargetChange::Set(target);
        }
        horizon_threads::relay::call_on_owner(|| {
            self.game
                .get()
                .living_change_target(mob, world, is_brain, target)
        })
    }
    fn can_entity_destroy(&self, mob: u32, pos: [i32; 3], vanilla: bool) -> bool {
        if !mod_api::__private::has_scoped_hook(mod_api::HookId::CanEntityDestroy) {
            return vanilla;
        }
        horizon_threads::relay::call_on_owner(|| {
            horizon_client::mobs::MobHooks::can_entity_destroy(self.game.get(), mob, pos, vanilla)
        })
    }
}

/// A turn ahead's `ModEffectTicks`: the game's, on the server thread. A mod effect's tick gets the
/// turn's level with the level's real attachments in it ([`on_owner`]), and its own hits go through
/// the same relayed damage hooks; an effect running out asks the expiry hook only while a mod
/// listens, as the game's dispatch would.
struct ProxyModEffects<'a, 'g> {
    game: horizon_threads::relay::OwnerOnly<'a, Game<'g>>,
}

impl horizon_client::mobs::ModEffectTicks for ProxyModEffects<'_, '_> {
    fn tick_mod_effect(
        &self,
        world: Option<&MobWorld<'_>>,
        level: &mut DamageLevel<'_>,
        effect: usize,
        mob: &mut Mob,
        tick_count: i32,
        amplifier: i32,
    ) -> bool {
        on_owner(level.reborrow(), |_, mut level| {
            horizon_client::mobs::ModEffectTicks::tick_mod_effect(
                self.game.get(),
                world,
                &mut level,
                effect,
                mob,
                tick_count,
                amplifier,
            )
        })
    }
    fn effect_expired(&self, mob: u32, effect: usize, amplifier: i32, cancel: &mut bool) {
        if !mod_api::__private::listened(mod_api::HookId::MobEffectExpired) {
            return;
        }
        horizon_threads::relay::call_on_owner(|| {
            horizon_client::mobs::ModEffectTicks::effect_expired(
                self.game.get(),
                mob,
                effect,
                amplifier,
                cancel,
            )
        })
    }
}

/// The game's answers a turn ahead asks for, each on the server thread: the AI's mob hooks, the mob
/// effect ticks and the goal host where the loop's view has them, and the game for the despawn
/// event.
struct Proxies<'a, 'g> {
    mob_hooks: Option<ProxyMobHooks<'a, 'g>>,
    mod_effects: Option<ProxyModEffects<'a, 'g>>,
    goal_host: Option<super::owner_calls::ProxyGoalHost<'a, 'g>>,
    game: horizon_threads::relay::OwnerOnly<'a, Game<'g>>,
}

/// Why a pass stayed serial, for `/async stats`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum SerialReason {
    /// Fewer than two threads.
    OneThread,
    /// A mod listens to this hook, which can't be answered while other turns run ([`SERIAL_HOOKS`]).
    Hook(&'static str),
    /// A native mod's mixin runs in mob turns.
    MobTurnMixin,
    /// A mod watches entity sections.
    Sections,
    /// A lingering cloud doses mobs between their turns.
    CloudDoses,
    /// Test seeds repeat per thread.
    TestSeeds,
    /// Too little work to share: this many turns could run ahead.
    TooFewTurns(usize),
    /// The serial pass is the faster one on this machine, or is being measured to compare
    /// (`choose.rs`): nanoseconds per mob of each mode, as measured so far.
    Chosen {
        parallel: Option<u32>,
        serial: Option<u32>,
        measuring: bool,
    },
}

impl SerialReason {
    pub(in crate::game) fn describe(self) -> String {
        match self {
            Self::OneThread => "only one thread is configured".to_owned(),
            Self::Hook(name) => {
                format!("a mod listens to {name}, which needs the whole game in the middle of a turn")
            }
            Self::MobTurnMixin => "a native mod's mixin runs in mob turns".to_owned(),
            Self::Sections => "a mod watches entity sections".to_owned(),
            Self::CloudDoses => "a lingering potion cloud doses mobs".to_owned(),
            Self::TestSeeds => "test seeds repeat per thread".to_owned(),
            Self::TooFewTurns(n) => format!("too little work to share ({n} turns could run ahead)"),
            Self::Chosen {
                parallel,
                serial,
                measuring,
            } => {
                let us = |ns: Option<u32>| {
                    ns.map_or("not measured yet".to_owned(), |ns| {
                        format!("{:.1} us per mob", ns as f64 / 1000.0)
                    })
                };
                if measuring {
                    format!(
                        "measuring the serial tick to compare (parallel {}, serial {})",
                        us(parallel),
                        us(serial)
                    )
                } else {
                    format!(
                        "serial is faster here (parallel {}, serial {}); parallel is tried again in a minute",
                        us(parallel),
                        us(serial)
                    )
                }
            }
        }
    }
}

/// What the pass lends the turns ahead: the loop's tick-start view and its choices.
pub(in crate::game) struct Pass<'p, 'w, 'l> {
    /// The level's mobs, lent mutably: the turns run in place.
    pub mobs: &'p mut JoinList<Mob>,
    /// The loop's own level, whose attachments the hooks run for helpers borrow ([`OwnerState`]).
    pub level: &'p mut DamageLevel<'l>,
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
    /// Whether a mod's pre-tick event canceled this mob's tick this pass (`TickRound::canceled`):
    /// the loop then leaves it as it is, so no turn may run ahead for it.
    pub canceled: &'p dyn Fn(u32) -> bool,
    /// A lingering cloud doses mobs between their turns this pass.
    pub doses_due: bool,
    /// The mobs ServerCore's activation range skips this tick (game/runtime/server_core): the loop
    /// only checks their despawning, as for a mob past the simulation distance.
    pub inactive: &'p FxHashSet<u32>,
}

/// What every helper reads: the parts of [`Pass`] the turns share, read-only.
struct Shared<'p, 'g, 'w> {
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
    /// What a serial turn's hits carry besides the level's attachments (`borrowed_tick.rs`).
    epoch: Option<mod_api::WorldEpoch>,
    entity_attachments: &'g FxHashMap<u32, Attachments>,
    block_registries: &'g horizon_client::command::args::Registries,
}

impl<'p, 'g, 'w> Shared<'p, 'g, 'w> {
    /// The shared view: the pass's read-only parts (copied out, so the pass stays free to lend its
    /// mobs and level) and the game's.
    fn of(
        pass: &Pass<'p, 'w, '_>,
        epoch: Option<mod_api::WorldEpoch>,
        entity_attachments: &'g FxHashMap<u32, Attachments>,
        block_registries: &'g horizon_client::command::args::Registries,
    ) -> Self {
        let base: &'p MobWorld<'w> = pass.base;
        Self {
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
            epoch,
            entity_attachments,
            block_registries,
        }
    }
}

/// One turn worked out ahead, in place: what the loop needs to finish it.
pub(in crate::game) struct Done {
    events: Vec<MobEvent>,
    kept: bool,
    /// The player a goal switched the mob to (`Some(None)`: the host).
    switched: Option<Option<u32>>,
    /// The block column the mob stood in at the pass's start, for the loop's checks.
    at: (i32, i32),
    nanos: u64,
    panic: Option<Box<dyn Any + Send>>,
    /// The contacts the turn left for its batch's end, queued again at the mob's place in the loop.
    contacts: Vec<horizon_client::block_contact::Pending>,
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
    /// The mob's id.
    id: u32,
    difficulty: LocalDifficulty,
    nearest_player: Option<horizon_core::geometry::Vec3>,
    conn: Option<u32>,
    pinned: bool,
    identity: Option<([i32; 4], u32)>,
}


/// A job with its mob, lent mutably to whichever thread takes it, and its result.
struct Item<'m> {
    job: Job,
    mob: &'m mut Mob,
    done: Option<Done>,
}

/// The pass's turns ahead, by mob id, and what the pass reports to `/async stats`.
#[derive(Default)]
pub(in crate::game) struct Ahead {
    done: FxHashMap<u32, Done>,
    /// The despawn checks worked out ahead (`[async] async_spawn`).
    despawns: FxHashMap<u32, Done>,
    level: Option<&'static str>,
    counts: LevelCounts,
    /// Each type's mobs and parallel turns this pass, by the type's address: named once per type at
    /// the pass's end (`/async stats`), not once per mob.
    by_type: FxHashMap<usize, (std::sync::Arc<horizon_client::mobs::MobType>, u32, u32)>,
    threads: usize,
    /// `(type, parallel, nanos)` of each turn, while a recording runs.
    turns: Vec<(String, bool, u64)>,
    recording: bool,
    /// The mode `choose.rs` picked for this pass, when it was the one that decided, with the
    /// pass's start and mob count: timed at the pass's end.
    choice: Option<(super::choose::Mode, Instant, u32)>,
}

impl Ahead {
    /// Whether `id`'s turn was worked out ahead: the loop then leaves its pushes for the pass's end
    /// and doesn't redo what the turn already did (its equipment's tick, the block changes).
    pub(in crate::game) fn holds(&self, id: u32) -> bool {
        self.done.contains_key(&id)
    }

    /// For a mob ticked ahead, the block column it stood in at the pass's start: the loop's checks
    /// before a turn (loaded, ticking, listed) read it as they would have before the turn moved it.
    pub(in crate::game) fn held_at(&self, id: u32) -> Option<(i32, i32)> {
        self.done.get(&id).map(|d| d.at)
    }

    /// `id`'s turn ahead, at its place in the loop. Handed over in every case: the mob already took
    /// its turn, in place, and must not take another. (`resuming` and `retried` concern mobs never
    /// ticked ahead: a paused serial turn, a rider's retry; a guest other than the one the turn was
    /// given is the drift of a mob that moved in its own turn.)
    pub(in crate::game) fn take(
        &mut self,
        id: u32,
        _seen_guest: Option<u32>,
        _resuming: bool,
        _retried: bool,
    ) -> Option<Done> {
        self.done.remove(&id)
    }

    /// An earlier turn's events wrote these mobs before their own turns: with the turns in place the
    /// writes land after them (the module's drift), so nothing is undone.
    pub(in crate::game) fn touched(&mut self, _events: &[MobEvent]) {}

    /// The loop hands its rows back to the game for a callback (a pause, a rider's retry, a mod's
    /// hook): the mobs ticked ahead keep their results, which the loop still finishes at their
    /// places (they took their turns already).
    pub(in crate::game) fn forget(&mut self) {}

    /// The loop's `checkDespawn` of a mob past the simulation distance: the check already done
    /// ahead, in place, or else `check` here.
    pub(in crate::game) fn despawn_or(
        &mut self,
        m: &mut Mob,
        check: impl FnOnce(&mut Mob) -> bool,
    ) -> bool {
        match self.despawns.remove(&m.id) {
            Some(Done {
                kept, panic: None, ..
            }) => kept,
            // A check that panicked ahead runs again here, where its panic is the loop's.
            _ => check(m),
        }
    }

    /// Finishes the turn ahead at the loop's place: its events after the loop's, its player switch
    /// into `bindings`. A panicked turn returns its payload for the loop's panic path.
    pub(in crate::game) fn install(
        &mut self,
        done: Done,
        slot: &mut Mob,
        events: &mut Vec<MobEvent>,
        bindings: &mut FxHashMap<u32, u32>,
    ) -> std::thread::Result<TickProgress> {
        let _span = horizon_client::spans::guard("async_install");
        let Done {
            events: mut produced,
            kept,
            switched,
            nanos,
            panic,
            contacts,
            ..
        } = done;
        // Where a serial turn would have queued them, a panicked one's included.
        super::owner_calls::give_back(contacts);
        if let Some(payload) = panic {
            return Err(payload);
        }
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
        if let Some(t) = self.by_type.get_mut(&(std::sync::Arc::as_ptr(&slot.kind) as usize)) {
            t.2 += 1;
        }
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
        let _span = horizon_client::spans::guard("async_drop");
        if let (Some(level), Some((mode, started, mobs))) = (self.level, self.choice) {
            super::choose::note(level, mode, started.elapsed().as_nanos() as u64, mobs);
        }
        if let Some(level) = self.level {
            for (_, (kind, mobs, parallel)) in self.by_type.drain() {
                let t = self.counts.types.entry(kind.id.clone()).or_default();
                t.0 += mobs;
                t.1 += parallel;
            }
            stats::record_pass(
                level,
                std::mem::take(&mut self.counts),
                self.threads,
                &self.turns,
            );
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
    /// The pass's turns ahead, run in place (module docs). Returns an empty [`Ahead`] when Async is
    /// off or the pass stays serial; the loop then runs exactly as upstream's.
    pub(in crate::game) fn async_mobs_ahead(&self, mut pass: Pass<'_, '_, '_>) -> Ahead {
        // The spans show in `/profiler` captures and `mob_tick_bench`; nothing is read while
        // spans are off.
        let _span = horizon_client::spans::guard("async_ahead");
        let started = Instant::now();
        #[cfg(feature = "mob-tick-bench")]
        {
            super::bench_setup();
            super::bench_hurt(pass.mobs);
        }
        // `/async stats` counts server ticks by the game time the passes see.
        let tick = pass.base.game_time as u64;
        if LAST_TICK.swap(tick, Ordering::Relaxed) != tick {
            stats::server_tick();
        }
        let mut ahead = Ahead::default();
        if !super::enabled() {
            return ahead;
        }
        // Mod calls from a helper go to this thread from now on (module docs).
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            mod_api::__private::set_owner_call(owner_call);
        });
        let _ = GAME_DAMAGE_HOOKS.set(self.damage_hooks);
        ahead.level = Some(pass.level_id);
        ahead.recording = stats::recording();
        let settings = super::settings();
        ahead.counts = LevelCounts {
            mobs: pass.mobs.len() as u32,
            ..LevelCounts::default()
        };
        for m in pass.mobs.iter() {
            ahead
                .by_type
                .entry(std::sync::Arc::as_ptr(&m.kind) as usize)
                .or_insert_with(|| (std::sync::Arc::clone(&m.kind), 0, 0))
                .1 += 1;
        }
        let threads = super::threads();
        let serial = if threads < 2 {
            Some(SerialReason::OneThread)
        } else if let Some(reason) = mods_keep_serial() {
            Some(reason)
        } else if !pass.sections_quiet {
            Some(SerialReason::Sections)
        } else if pass.doses_due {
            Some(SerialReason::CloudDoses)
        } else if horizon_client::random_source::repeating_per_thread() {
            Some(SerialReason::TestSeeds)
        } else if super::choose::mode(pass.level_id) == super::choose::Mode::Serial {
            // Serial is faster here, or is being measured: this pass is timed for the choice.
            ahead.choice = Some((super::choose::Mode::Serial, started, pass.mobs.len() as u32));
            let (parallel, serial, measuring) = super::choose::averages(pass.level_id);
            Some(SerialReason::Chosen {
                parallel: parallel.map(|ns| ns as u32),
                serial: serial.map(|ns| ns as u32),
                measuring,
            })
        } else {
            None
        };
        if let Some(reason) = serial {
            ahead.counts.serial = Some(reason);
            return ahead;
        }
        let host_uuid = if self.player.is_some() {
            self.level.player_uuid
        } else {
            None
        };
        let jobs_span = horizon_client::spans::guard("async_jobs");
        let mut jobs = self.ahead_jobs(&mut pass, &settings);
        // Neighbours together, as the Java mod groups entities by 4x4-chunk section
        // (`EntityTickPlanner.sectionKey`): the pool's parts are runs of this order, so one
        // thread works on mobs that read the same chunks. Stable, so the list's order stays
        // within a section; the results are keyed by mob id, so nothing else depends on it.
        jobs.sort_by_key(|job| section_key(&pass.mobs[job.slot]));
        drop(jobs_span);
        let turns = jobs.iter().filter(|j| j.work == Work::Turn).count();
        // Despawn checks are cheap: they share out only along with the turns.
        if turns < 2 || turns as f64 * nanos_per_turn() < MIN_PARALLEL_NANOS {
            ahead.counts.serial = Some(SerialReason::TooFewTurns(turns));
            return ahead;
        }
        // A parallel pass the choice ran: timed at its end, against the serial passes.
        ahead.choice = Some((super::choose::Mode::Parallel, started, pass.mobs.len() as u32));
        let players = selection_players(self, &pass);
        let rebuild = hookless(pass.base);
        let shared = Shared::of(
            &pass,
            self.native_lifecycle.epoch(),
            &self.entity_attachments,
            &self.pack.block_registries,
        );
        let proxies = Proxies {
            mob_hooks: pass.base.mob_hooks.is_some().then(|| ProxyMobHooks {
                game: horizon_threads::relay::OwnerOnly::new(self),
            }),
            mod_effects: pass.base.mod_effects.is_some().then(|| ProxyModEffects {
                game: horizon_threads::relay::OwnerOnly::new(self),
            }),
            goal_host: pass.base.goal_host.is_some().then(|| {
                super::owner_calls::ProxyGoalHost {
                    game: horizon_threads::relay::OwnerOnly::new(self),
                }
            }),
            game: horizon_threads::relay::OwnerOnly::new(self),
        };
        // Each job's mob, lent mutably and once: the list's slots are taken one by one.
        let mut slots: Vec<Option<&mut Mob>> = pass.mobs.iter_mut().map(Some).collect();
        let mut items: Vec<Item<'_>> = jobs
            .into_iter()
            .filter_map(|job| {
                let mob = slots.get_mut(job.slot)?.take()?;
                Some(Item {
                    job,
                    mob,
                    done: None,
                })
            })
            .collect();
        drop(slots);
        // The lent level's attachments, out of the loop's level for the pass and lent to the hooks
        // this thread runs for the helpers; back in the loop's level after, a panic included.
        let mut state = OwnerState {
            attachments: Attachments::default(),
            syncs: FxHashSet::default(),
            hooks: self.damage_hooks,
        };
        pass.level
            .swap_attachments(&mut state.attachments, &mut state.syncs);
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            horizon_threads::relay::owner_scope(&mut state, || {
                horizon_client::spans::time("async_turns", || {
                    run_jobs(
                        &shared,
                        &rebuild,
                        &proxies,
                        &mut items,
                        threads,
                        host_uuid,
                        &players,
                    )
                })
            })
        }));
        pass.level
            .swap_attachments(&mut state.attachments, &mut state.syncs);
        let nanos = match ran {
            Ok(nanos) => nanos,
            Err(payload) => std::panic::resume_unwind(payload),
        };
        fold_cost(turns, nanos);
        ahead.threads = threads;
        for item in items {
            let Some(done) = item.done else { continue };
            match item.job.work {
                Work::Turn => ahead.done.insert(item.job.id, done),
                Work::Despawn { .. } => ahead.despawns.insert(item.job.id, done),
            };
        }
        ahead
    }

    /// The mobs whose turn may run ahead, with what the loop would give each turn.
    fn ahead_jobs(
        &self,
        pass: &mut Pass<'_, '_, '_>,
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
                || (pass.canceled)(m.id)
            {
                continue;
            }
            let (bx, bz) = (m.position.x.floor() as i32, m.position.z.floor() as i32);
            if !base.world.loaded(bx, bz) || !(pass.listed)(bx, bz) {
                continue;
            }
            if !(pass.ticking)(bx, bz) || pass.inactive.contains(&m.id) {
                // In the tick list but past the simulation distance (or skipped by the activation
                // range): the loop only checks
                // despawning (#20587), which Async's async spawn shares out too.
                // While a mod listens to `mob_despawn`, the loop asks it before the check.
                if settings.async_spawn
                    && !mod_api::__private::listened(mod_api::HookId::MobDespawn)
                {
                    let peaceful = self.world.health_rules.difficulty
                        == horizon_world::food::Difficulty::Peaceful;
                    jobs.push(Job {
                        work: Work::Despawn { peaceful },
                        slot,
                        id: m.id,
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
                id: m.id,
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

/// The 4x4-chunk section a mob stands in (the Java mod's `sectionKey`: chunk `>> 2`).
fn section_key(m: &Mob) -> (i32, i32) {
    (
        (m.position.x.floor() as i32) >> 6,
        (m.position.z.floor() as i32) >> 6,
    )
}

/// The players a mob's goals may switch to, when the loop builds a selection (two players or
/// more, `borrowed_tick.rs`), with the players' kill credits.
fn selection_players(game: &Game<'_>, pass: &Pass<'_, '_, '_>) -> Option<(Vec<TickPlayer>, Vec<(u32, u32)>)> {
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
/// `mob_tick_bench` only: what the turns ahead cost, printed every [`diag::EVERY`] parallel passes.
#[cfg(feature = "mob-tick-bench")]
mod diag {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    pub(super) const EVERY: u64 = 50;
    pub(super) static PASSES: AtomicU64 = AtomicU64::new(0);
    pub(super) static WALL: AtomicU64 = AtomicU64::new(0);
    pub(super) static SUM: AtomicU64 = AtomicU64::new(0);
    pub(super) static TURNS: AtomicU64 = AtomicU64::new(0);
    pub(super) static THREADS: AtomicU64 = AtomicU64::new(0);
    pub(super) static SEEN: Mutex<Vec<std::thread::ThreadId>> = Mutex::new(Vec::new());
    pub(super) fn saw_thread() {
        let id = std::thread::current().id();
        let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !seen.contains(&id) {
            seen.push(id);
        }
    }
    pub(super) fn pass_done(lanes: usize, wall: u64) {
        let threads = {
            let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let n = seen.len() as u64;
            seen.clear();
            n
        };
        THREADS.fetch_add(threads, Ordering::Relaxed);
        WALL.fetch_add(wall, Ordering::Relaxed);
        let passes = PASSES.fetch_add(1, Ordering::Relaxed) + 1;
        if passes % EVERY == 0 {
            let take = |a: &AtomicU64| a.swap(0, Ordering::Relaxed) as f64;
            let (wall, sum, turns, threads) = (take(&WALL), take(&SUM), take(&TURNS), take(&THREADS));
            let n = EVERY as f64;
            eprintln!(
                "async diag: lanes {lanes}, threads that ran parts {:.1}, per pass: wall {:.3} ms, turns summed {:.3} ms ({:.1}x the wall), {:.0} turns",
                threads / n,
                wall / n / 1e6,
                sum / n / 1e6,
                if wall > 0.0 { sum / wall } else { 0.0 },
                turns / n,
            );
        }
    }
}

/// Runs the items' jobs in place on the persistent `tick-helper` pool (`parallel::par_chunks_mut_on`,
/// the server thread taking parts too), filling each item's result; returns the summed time of the
/// turns.
fn run_jobs<'w>(
    pass: &Shared<'_, '_, 'w>,
    rebuild: &(impl Fn() -> MobWorld<'w> + Sync),
    proxies: &Proxies<'_, '_>,
    items: &mut [Item<'_>],
    threads: usize,
    host_uuid: Option<[i32; 4]>,
    players: &Option<(Vec<TickPlayer>, Vec<(u32, u32)>)>,
) -> u64 {
    let level = horizon_client::block_contact::current_level();
    let tnt = horizon_client::mobs::sulfur_cube::tnt_explodes();
    let lookup = HostLookup(host_uuid);
    let caller = std::thread::current().id();
    let nanos = AtomicU64::new(0);
    // The server thread's block state index, lent to the helpers for their parts: immutable, so they
    // convert states and route block parts as this thread does (`block_state::easy`).
    let index = crate::game::api_values::block_state::current().ok();
    // One part of the items, on whichever thread takes it. What a turn reads from its thread (the
    // level, the TNT rule, the block state index) is set for the part and put back after it, so
    // nothing of it stays on a pool thread for another phase; upstream's mob lanes set the same
    // (`mob_islands.rs`).
    let part = |part: &mut [Item<'_>]| {
        // Listed for the watchdog's hang report while a helper works on it.
        let _watch = (std::thread::current().id() != caller).then(super::watch_helper);
        #[cfg(feature = "mob-tick-bench")]
        diag::saw_thread();
        let before = horizon_client::mobs::sulfur_cube::tnt_explodes();
        horizon_client::mobs::sulfur_cube::set_tnt_explodes(tnt);
        let own_index = if std::thread::current().id() == caller {
            None
        } else {
            Some(index.clone())
        };
        let mut run_part = || horizon_client::block_contact::in_level(level, || {
            let selection = players.as_ref().and_then(|(players, credits)| {
                PlayerSelection::new(players.clone(), None).map(|s| s.with_credits(credits.clone()))
            });
            let mut spent_turns = 0u64;
            for item in part.iter_mut() {
                let started = Instant::now();
                let done = match item.job.work {
                    Work::Turn => turn_in_place(
                        pass,
                        &item.job,
                        item.mob,
                        rebuild,
                        proxies,
                        &lookup,
                        selection.as_ref(),
                    ),
                    Work::Despawn { peaceful } => {
                        despawn_in_place(&item.job, item.mob, rebuild, peaceful)
                    }
                };
                let spent = started.elapsed().as_nanos() as u64;
                if item.job.work == Work::Turn {
                    spent_turns += spent;
                }
                item.done = Some(Done { nanos: spent, ..done });
            }
            nanos.fetch_add(spent_turns, Ordering::Relaxed);
            #[cfg(feature = "mob-tick-bench")]
            {
                diag::SUM.fetch_add(spent_turns, Ordering::Relaxed);
                diag::TURNS.fetch_add(
                    part.iter().filter(|i| i.job.work == Work::Turn).count() as u64,
                    Ordering::Relaxed,
                );
            }
        });
        match own_index {
            Some(index) => horizon_gameplay::api_values::block_state::easy::lend(index, run_part),
            None => run_part(),
        }
        horizon_client::mobs::sulfur_cube::set_tnt_explodes(before);
    };
    // The game's persistent `tick-helper` pool, as the Java mod keeps one pool for the server's life:
    // no thread is started per pass, the helpers run behind the server thread's priority, and the
    // server thread takes parts too. If another phase holds the helpers, every part runs here; if
    // the pool couldn't start, `helper_lanes` is 1 and so do they. Parts of about the Java mod's
    // task size, at least one per lane.
    let lanes = threads.min(horizon_client::parallel::helper_lanes()).max(1);
    #[cfg(feature = "mob-tick-bench")]
    let lanes = std::env::var("HORIZON_ASYNC_LANES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .map_or(lanes, |n| n.max(1));
    let chunk = ((TARGET_PART_NANOS / nanos_per_turn().max(1.0)) as usize)
        .clamp(1, items.len().div_ceil(lanes).max(1));
    #[cfg(feature = "mob-tick-bench")]
    let wall = Instant::now();
    // The server thread serves the helpers' mod calls between its own parts (module docs).
    horizon_client::parallel::par_chunks_mut_relayed(items, chunk, lanes, part);
    #[cfg(feature = "mob-tick-bench")]
    diag::pass_done(lanes, wall.elapsed().as_nanos() as u64);
    nanos.into_inner()
}

/// One mob's turn ahead, in place, as the loop would run it (`borrowed_tick.rs`): the equipment's
/// tick, the block changes, the lent player, then `Mob::tick`. A panic is caught here with the mob as
/// the turn left it, for the loop's panic path.
fn turn_in_place<'w>(
    pass: &Shared<'_, '_, 'w>,
    job: &Job,
    m: &mut Mob,
    rebuild: &(impl Fn() -> MobWorld<'w> + Sync),
    proxies: &Proxies<'_, '_>,
    lookup: &HostLookup,
    selection: Option<&PlayerSelection>,
) -> Done {
    let at = (m.position.x.floor() as i32, m.position.z.floor() as i32);
    let mut events = Vec::new();
    let mut switched = None;
    // The pass's tick-start view, which every view a turn ahead builds reads.
    macro_rules! lend {
        ($w:expr) => {{
            let w = $w;
            w.others = pass.snapshot;
            w.others_grid = Some(pass.grid);
            w.others_index = Some(pass.index);
            w.others_villagers = Some(pass.villagers);
            w.village = Some(pass.village);
            w.species_slots = Some(pass.species_slots);
            w.others_solid = Some(pass.solid);
            w.who_lookup = Some(lookup);
        }};
    }
    let (run, contacts) = super::owner_calls::turn_contacts(|| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // `MobDespawnEvent` first, against the loop's own view for it: the level's player.
        if mod_api::__private::listened(mod_api::HookId::MobDespawn) {
            let mut w = rebuild();
            lend!(&mut w);
            w.mob_hooks = proxies.mob_hooks.as_ref().map(|h| h as _);
            w.mod_effects = proxies.mod_effects.as_ref().map(|e| e as _);
            w.goal_host = proxies.goal_host.as_ref().map(|g| g as _);
            super::owner_calls::despawn_event(proxies.game, m, &w, pass.epoch);
        }
        super::super::inventory_tick::equipment_inventory_tick(
            pass.world,
            pass.facts,
            pass.level_id,
            &mut m.extra.equipment,
        );
        let mut w = rebuild();
        lend!(&mut w);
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
        if let Some(hooks) = &proxies.mob_hooks {
            w.mob_hooks = Some(hooks);
        }
        if let Some(effects) = &proxies.mod_effects {
            w.mod_effects = Some(effects);
        }
        if let Some(host) = &proxies.goal_host {
            w.goal_host = Some(host);
        }
        let tick_selection = match (selection, job.identity) {
            (Some(selection), Some((_, entity_id))) if selection.reset(entity_id, job.pinned) => {
                Some(selection)
            }
            _ => None,
        };
        w.player_selection = tick_selection;
        horizon_client::mobs::blocks_changed(m, &w, pass.path_changes);
        if let (Some(conn), Some(view)) = (job.conn, &w.player) {
            m.ai.guest_identity = Some((conn, view.uuid));
        }
        let mut random = horizon_core::random::LevelRandom::for_level(
            horizon_client::parallel::mob_turn_random(m.id, w.game_time),
        );
        // The turn's own empty set stands in for the lent level's attachments: only a mod's hook
        // reaches them, and it runs on the server thread with the real ones swapped in (`on_owner`).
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
        .with_attributes(pass.attributes)
        .with_hooks(&TURN_DAMAGE)
        .with_block_registries(pass.block_registries)
        .with_epoch(pass.epoch)
        .with_entity_attachments(pass.entity_attachments);
        let kept = m.tick(&w, &mut level, &mut events);
        if let Some(selection) = tick_selection
            && selection.has_switched()
            && let Some(player) = selection.selected()
        {
            switched = Some(player.connection);
        }
        kept
    })));
    match run {
        Ok(kept) => Done {
            events,
            kept,
            switched,
            at,
            nanos: 0,
            panic: None,
            contacts,
        },
        // The loop takes its panic path for it, as for a serial turn's panic; what the turn sent
        // before it panicked goes with it.
        Err(payload) => Done {
            events: Vec::new(),
            kept: true,
            switched: None,
            at,
            nanos: 0,
            panic: Some(payload),
            contacts,
        },
    }
}

/// One mob's `checkDespawn` ahead, in place, against the pass's base view as the loop gives it.
fn despawn_in_place<'w>(
    job: &Job,
    m: &mut Mob,
    rebuild: &(impl Fn() -> MobWorld<'w> + Sync),
    peaceful: bool,
) -> Done {
    let at = (m.position.x.floor() as i32, m.position.z.floor() as i32);
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let w = rebuild();
        horizon_client::mobs::ai::despawn_check(m, &w, job.nearest_player, peaceful)
    }));
    let (kept, panic) = match run {
        Ok(kept) => (kept, None),
        Err(payload) => (true, Some(payload)),
    };
    Done {
        events: Vec::new(),
        kept,
        switched: None,
        at,
        nanos: 0,
        panic,
        contacts: Vec::new(),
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
