//! easy-horizon (Async): the rest of what a turn ahead hands the server thread, beside the hits and
//! the AI's mob hooks in `mobs.rs`:
//! - the goal host ([`ProxyGoalHost`]): a mod entity part's goals and behaviors, and the event views
//!   of the target change, the despawn check and a mod effect's tick, read the game through it;
//! - the despawn event before the turn ([`despawn_event`]), which the loop asks for a serial turn;
//! - the block contact hooks that get the turn's level ([`contact_hooks`], [`restitution_hooks`]):
//!   their parts run with the level's real attachments, as `mobs.rs`'s hits do;
//! - the contacts a turn leaves for its batch's end ([`turn_contacts`]), handed back at the mob's
//!   place in the loop, so the batch delivers them in the serial order.
//!
//! Every call here runs inline wherever no Async helper work runs (`horizon_threads::relay`): the
//! server thread outside a pass, and every other thread, are unchanged.
use super::super::Game;
use horizon_client::block_contact::{self, Pending};
use horizon_client::health::DamageLevel;
use horizon_client::mobs::{
    Mob, MobWorld,
    goals::Cx,
    part_goals::{BehaviorOp, GoalHost, GoalOp},
};
use horizon_threads::relay::{OwnerOnly, call_on_owner};

/// The goal host a turn ahead lends its view: the game's, each answer asked on the server thread.
pub(super) struct ProxyGoalHost<'a, 'g> {
    pub(super) game: OwnerOnly<'a, Game<'g>>,
}

impl GoalHost for ProxyGoalHost<'_, '_> {
    fn epoch(&self) -> Option<mod_api::WorldEpoch> {
        call_on_owner(|| GoalHost::epoch(self.game.get()))
    }
    fn last_hurt_mob_record(&self, living: mod_api::LivingRef) -> Option<(u32, i32)> {
        call_on_owner(|| GoalHost::last_hurt_mob_record(self.game.get(), living))
    }
    fn merchant_is_live(&self, mob: &Mob) -> bool {
        call_on_owner(|| GoalHost::merchant_is_live(self.game.get(), mob))
    }
    fn merchant_offers_lent(&self, mob: &Mob) -> Option<Vec<mod_api::MerchantOffer>> {
        call_on_owner(|| GoalHost::merchant_offers_lent(self.game.get(), mob))
    }
    fn merchant_trading_player_lent(&self, mob: &Mob) -> Option<mod_api::PlayerRef> {
        call_on_owner(|| GoalHost::merchant_trading_player_lent(self.game.get(), mob))
    }
    fn merchant_trade_state_lent(&self, mob: &Mob) -> (i32, i32) {
        call_on_owner(|| GoalHost::merchant_trade_state_lent(self.game.get(), mob))
    }
    fn player_passenger_seats(&self, vehicle: u32) -> Vec<(i64, u32)> {
        call_on_owner(|| GoalHost::player_passenger_seats(self.game.get(), vehicle))
    }
    fn mob_player_controls(&self, mob: &Mob, player: u32) -> bool {
        call_on_owner(|| GoalHost::mob_player_controls(self.game.get(), mob, player))
    }
    fn mob_dismount_location(
        &self,
        vehicle: Option<&Mob>,
        vehicle_id: u32,
        rider: Option<&Mob>,
        passenger: mod_api::EntityRef,
    ) -> Option<[f64; 3]> {
        call_on_owner(|| {
            GoalHost::mob_dismount_location(self.game.get(), vehicle, vehicle_id, rider, passenger)
        })
    }
    fn mob_can_use_portal(&self, mob: &Mob) -> bool {
        call_on_owner(|| GoalHost::mob_can_use_portal(self.game.get(), mob))
    }
    fn mob_is_climbing(&self, mob: &Mob) -> bool {
        call_on_owner(|| GoalHost::mob_is_climbing(self.game.get(), mob))
    }
    fn mob_player_credit(&self, mob: &Mob) -> Option<Option<u32>> {
        call_on_owner(|| GoalHost::mob_player_credit(self.game.get(), mob))
    }
    fn living_entity_in_any_dimension(&self, id: u32) -> Option<mod_api::EntityRef> {
        call_on_owner(|| GoalHost::living_entity_in_any_dimension(self.game.get(), id))
    }
    fn living_entity_by_uuid_in_any_dimension(&self, uuid: [i32; 4]) -> Option<mod_api::EntityRef> {
        call_on_owner(|| GoalHost::living_entity_by_uuid_in_any_dimension(self.game.get(), uuid))
    }
    fn reserve_path_search(&self) -> bool {
        call_on_owner(|| GoalHost::reserve_path_search(self.game.get()))
    }
    fn mob_target(
        &self,
        mob: &Mob,
        actor: &Mob,
        world: &MobWorld<'_>,
    ) -> Option<mod_api::LivingRef> {
        call_on_owner(|| GoalHost::mob_target(self.game.get(), mob, actor, world))
    }
    fn mob_pick(
        &self,
        mob: &Mob,
        level: mod_api::LevelRef,
        from: [f64; 3],
        to: [f64; 3],
        fluids: mod_api::ClipFluid,
    ) -> Option<mod_api::ClipHit> {
        call_on_owner(|| GoalHost::mob_pick(self.game.get(), mob, level, from, to, fluids))
    }
    fn mob_tags(&self, mob: &Mob) -> Option<Vec<String>> {
        call_on_owner(|| GoalHost::mob_tags(self.game.get(), mob))
    }
    fn mob_known_uuid(&self, id: u32) -> Option<u128> {
        call_on_owner(|| GoalHost::mob_known_uuid(self.game.get(), id))
    }
    fn mob_name(&self, mob: &Mob, actor: &Mob, world: &MobWorld<'_>) -> String {
        call_on_owner(|| GoalHost::mob_name(self.game.get(), mob, actor, world))
    }
    fn mob_added_to_level(&self, mob: &Mob) -> bool {
        call_on_owner(|| GoalHost::mob_added_to_level(self.game.get(), mob))
    }
    fn mob_portal_cooldown(&self, mob: &Mob) -> i32 {
        call_on_owner(|| GoalHost::mob_portal_cooldown(self.game.get(), mob))
    }
    fn mob_invulnerable_to_damage(&self, mob: &Mob, damage_type: &str) -> bool {
        call_on_owner(|| GoalHost::mob_invulnerable_to_damage(self.game.get(), mob, damage_type))
    }
    fn mob_on_block(&self, mob: &Mob) -> [i32; 3] {
        call_on_owner(|| GoalHost::mob_on_block(self.game.get(), mob))
    }
    fn entities_team_damage_allowed(
        &self,
        entity: mod_api::EntityRef,
        entity_mob: Option<&Mob>,
        source: mod_api::EntityRef,
        source_mob: Option<&Mob>,
        actor: &Mob,
        world: &MobWorld<'_>,
    ) -> Option<bool> {
        call_on_owner(|| {
            GoalHost::entities_team_damage_allowed(
                self.game.get(),
                entity,
                entity_mob,
                source,
                source_mob,
                actor,
                world,
            )
        })
    }
    fn run_goal(
        &self,
        goal: &mut Box<dyn mod_api::Goal>,
        m: &mut Mob,
        cx: &mut Cx<'_, '_, '_>,
        op: GoalOp,
        mod_id: &'static str,
        part: &'static str,
    ) -> Option<bool> {
        call_on_owner(|| GoalHost::run_goal(self.game.get(), goal, m, cx, op, mod_id, part))
    }
    fn run_behavior(
        &self,
        behavior: &mut Box<dyn mod_api::Behavior>,
        m: &mut Mob,
        w: &MobWorld<'_>,
        op: BehaviorOp,
        mod_id: &'static str,
        part: &'static str,
    ) -> Option<bool> {
        call_on_owner(|| GoalHost::run_behavior(self.game.get(), behavior, m, w, op, mod_id, part))
    }
}

/// `MobDespawnEvent` for a turn ahead, before it, as the loop asks it before a serial turn
/// (`borrowed_tick.rs`), against the same view: the pass's tick-start rows and the level's own
/// player. Its answer is the mob's for the turn's `checkDespawn`.
pub(super) fn despawn_event(
    game: OwnerOnly<'_, Game<'_>>,
    m: &mut Mob,
    world: &MobWorld<'_>,
    epoch: Option<mod_api::WorldEpoch>,
) {
    // The wither overrides `checkDespawn` without `super`, and a mannequin never checks it.
    if !mod_api::__private::listened(mod_api::HookId::MobDespawn)
        || matches!(
            m.species(),
            horizon_client::mobs::Species::Wither | horizon_client::mobs::Species::Mannequin
        )
    {
        return;
    }
    let Some(epoch) = epoch else {
        return;
    };
    let (id, kind, at) = (
        m.id,
        std::sync::Arc::clone(&m.kind),
        [m.position.x, m.position.y, m.position.z],
    );
    let mut result = mod_api::Despawn::default();
    call_on_owner(|| {
        let game = game.get();
        game.native_mob_despawn_in_tick(
            m,
            world,
            game.dim.id(),
            mod_api::MobRef::new(mod_api::EntityRef::new(epoch, id)),
            &kind.id,
            at,
            &mut result,
        );
    });
    m.despawn = result;
}

/// The game's block contact hooks, bound once so the wrappers below can reach them.
static GAME_CONTACTS: std::sync::OnceLock<block_contact::Hooks> = std::sync::OnceLock::new();
static GAME_RESTITUTION: std::sync::OnceLock<block_contact::RestitutionHooks> =
    std::sync::OnceLock::new();

fn game_contacts() -> &'static block_contact::Hooks {
    GAME_CONTACTS.get().expect("the block contact hooks are bound first")
}

/// `f` on `level` on the server thread, with the lent level's attachments in it (`mobs.rs`).
fn level_on_owner<R>(level: &mut DamageLevel<'_>, f: impl FnOnce(&mut DamageLevel<'_>) -> R) -> R {
    super::mobs::on_owner(level.reborrow(), |_, mut level| f(&mut level))
}

/// The game's block contact hooks as the simulation gets them: the ones that hand a part the
/// turn's level run with that level's real attachments, on the server thread; the rest unchanged
/// (their gates and dispatch reach the server thread on their own). Named field by field, so a
/// hook upstream adds fails to compile here and is decided on purpose.
pub(in crate::game) fn contact_hooks(game: block_contact::Hooks) -> block_contact::Hooks {
    let g = GAME_CONTACTS.get_or_init(|| game);
    block_contact::Hooks {
        step_on: g.step_on,
        step_listens: g.step_listens,
        step_parts: g.step_parts,
        any_inside: g.any_inside,
        inside_listens: g.inside_listens,
        pass_listens: g.pass_listens,
        fall_listens: g.fall_listens,
        bounce_listens: g.bounce_listens,
        fall_on: |dimension, level, contact, distance, damage, writes| {
            level_on_owner(level, |level| {
                (game_contacts().fall_on)(dimension, level, contact, distance, damage, writes)
            })
        },
        bounce_on: |dimension, level, contact, distance, movement| {
            level_on_owner(level, |level| {
                (game_contacts().bounce_on)(dimension, level, contact, distance, movement)
            })
        },
        inside_fire: |level, dimension, contact, precise, swept, staged, writes| {
            level_on_owner(level, |level| {
                (game_contacts().inside_fire)(
                    level, dimension, contact, precise, swept, staged, writes,
                )
            })
        },
    }
}

/// The game's bounce restitution hooks, as [`contact_hooks`] binds the contacts.
pub(in crate::game) fn restitution_hooks(
    game: block_contact::RestitutionHooks,
) -> block_contact::RestitutionHooks {
    let g = GAME_RESTITUTION.get_or_init(|| game);
    block_contact::RestitutionHooks {
        listens: g.listens,
        restitution: |level, contact, factor| {
            level_on_owner(level, |level| {
                (GAME_RESTITUTION
                    .get()
                    .expect("the restitution hooks are bound first")
                    .restitution)(level, contact, factor)
            })
        },
    }
}

/// `turn` with this thread's pending contacts set aside: what it returns, and the contacts it left
/// for its batch's end, in their order. The thread's own come back after. (`turn` catches its own
/// panics; should one still pass through, the thread's own come back and the turn's are dropped
/// with the unwinding pass.)
pub(super) fn turn_contacts<R>(turn: impl FnOnce() -> R) -> (R, Vec<Pending>) {
    struct Restore(Option<Vec<Pending>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(before) = self.0.take() {
                drop(block_contact::take_pending());
                give_back(before);
            }
        }
    }
    let mut restore = Restore(Some(block_contact::take_pending()));
    let r = turn();
    let mine = block_contact::take_pending();
    if let Some(before) = restore.0.take() {
        give_back(before);
    }
    (r, mine)
}

/// Queues `contacts` again on this thread, after the ones already queued, as they were noted.
pub(super) fn give_back(contacts: Vec<Pending>) {
    for contact in contacts {
        match contact {
            Pending::Landed(landed) => {
                block_contact::landed(landed.state, landed.position, landed.writes);
            }
            Pending::InsideWritten(written) => {
                block_contact::inside_written(written.state, written.position, written.writes);
            }
            Pending::MinecartPass(pass) => {
                block_contact::minecart_pass(pass.entity, pass.state, pass.position);
            }
        }
    }
}
