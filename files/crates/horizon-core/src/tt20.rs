//! tt20 (github.com/snackbag/tt20), built into the dedicated server (easy-horizon). When the
//! server runs below 20 ticks a second, timers counted in ticks are shortened, or the ticks the
//! server missed are applied on top, so they take about as long in real time as at 20 TPS. It
//! only treats the symptoms: a slow tick stays as slow. Off unless `server.toml`'s `[tt20]` turns
//! it on (`horizon_server_files::tt20`, the game's `tt20` module).
//!
//! This module holds what every crate that times something reads: which parts are on, the TPS the
//! timers are scaled by, and the missed ticks to apply during the current tick. The server thread
//! writes them between ticks ([`Meter::tick`] after each tick, [`set_active`] and the other
//! setters on a config change), so one tick reads the same values from start to end, on helper
//! threads too. Everything reads "off" (vanilla) until the dedicated server installs settings.
//!
//! The math is tt20's: a timer of `t` ticks becomes `t × TPS / 20` (an int timer rounded up, never
//! below 1), a per-tick amount becomes `x × 20 / TPS`. The TPS used is the average of the last 40
//! ticks. tt20 takes the lower of that and the last tick's, but then one slow tick (an autosave)
//! makes the next tick's timers tiny: a bite started right after it is eaten in one tick. The
//! ticks a slow tick missed are still applied on top, as in tt20.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// tt20's `TPSCalculator.MAX_TPS`.
pub const MAX_TPS: f64 = 20.0;
/// tt20's `TPSCalculator.FULL_TICK`: a tick's length at 20 TPS, in milliseconds.
const FULL_TICK_MS: u64 = 50;
/// tt20's `historyLimit`: the ticks the average TPS covers.
const HISTORY: usize = 40;

/// One of tt20's accelerations, each turned on by its own `[tt20]` key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Part {
    /// Ticking block entities tick once more for each missed tick (`block_entity_acceleration`).
    BlockEntity = 1 << 0,
    /// A player's dig progress per tick (`block_breaking_acceleration`).
    BlockBreaking = 1 << 1,
    /// An item's use time: eating, drinking (`eating_acceleration`).
    Eating = 1 << 2,
    /// Effects tick once more for each missed tick (`potion_effect_acceleration`).
    PotionEffect = 1 << 3,
    /// Water's and lava's tick delay (`fluid_acceleration`).
    Fluid = 1 << 4,
    /// An item entity's pickup delay (`pickup_acceleration`).
    Pickup = 1 << 5,
    /// The time in a nether portal before it takes the entity (`portal_acceleration`).
    Portal = 1 << 6,
    /// A player's sleep counter (`sleeping_acceleration`).
    Sleeping = 1 << 7,
    /// A bow's power at release (`bow_acceleration`).
    Bow = 1 << 8,
    /// A crossbow's charge time (`crossbow_acceleration`).
    Crossbow = 1 << 9,
    /// The `randomTickSpeed` the random ticks use (`random_tickspeed_acceleration`).
    RandomTickSpeed = 1 << 10,
    /// A baby's growth and a parent's breeding pause (`mob_timer_acceleration`).
    MobTimer = 1 << 11,
    /// A warden's dig cooldown (`warden_acceleration`).
    Warden = 1 << 12,
    /// A sculk shrieker's shriek (`shrieker_acceleration`).
    Shrieker = 1 << 13,
    /// Primed TNT's fuse (`tnt_acceleration`).
    Tnt = 1 << 14,
    /// The hurt cooldown after a hit (`iframe_acceleration`).
    Iframe = 1 << 15,
    /// Item cooldowns: ender pearls, chorus fruit, shields (`item_cooldown_acceleration`).
    ItemCooldown = 1 << 16,
}

/// The parts on, as [`Part`] bits; 0 while `[tt20]` is off.
static ACTIVE: AtomicU32 = AtomicU32::new(0);
/// `vanilla_lagback`: a move that is too quick is sent back, as in vanilla.
static VANILLA_LAGBACK: AtomicBool = AtomicBool::new(true);
/// `server_watchdog`: the watchdog stops a server whose tick hangs, as in vanilla.
static WATCHDOG: AtomicBool = AtomicBool::new(true);
/// tt20's `getMostAccurateTPS`, as `f64` bits.
static ACCURATE: AtomicU64 = AtomicU64::new(MAX_TPS.to_bits());
/// tt20's `applicableMissedTicks` for the tick running now.
static MISSED: AtomicU32 = AtomicU32::new(0);

/// Sets the parts that are on ([`Part`] bits, 0 for none).
pub fn set_active(parts: u32) {
    ACTIVE.store(parts, Ordering::Relaxed);
}
/// Whether `part` is on.
pub fn on(part: Part) -> bool {
    ACTIVE.load(Ordering::Relaxed) & part as u32 != 0
}
/// Sets `vanilla_lagback`.
pub fn set_vanilla_lagback(on: bool) {
    VANILLA_LAGBACK.store(on, Ordering::Relaxed);
}
/// Whether a move that is too quick is sent back (`vanilla_lagback`, on by default). tt20 reads
/// it whether or not the rest is enabled.
pub fn vanilla_lagback() -> bool {
    VANILLA_LAGBACK.load(Ordering::Relaxed)
}
/// Sets `server_watchdog`.
pub fn set_watchdog(on: bool) {
    WATCHDOG.store(on, Ordering::Relaxed);
}
/// Whether the watchdog may stop a hung server (`server_watchdog`, on by default). tt20 reads it
/// whether or not the rest is enabled.
pub fn watchdog() -> bool {
    WATCHDOG.load(Ordering::Relaxed)
}
/// The TPS timers are scaled by: the average of the last 40 ticks, 20 at most.
pub fn accurate_tps() -> f64 {
    f64::from_bits(ACCURATE.load(Ordering::Relaxed))
}
/// The missed ticks `part` applies during this tick: 0 while it is off.
pub fn missed(part: Part) -> u32 {
    if on(part) {
        MISSED.load(Ordering::Relaxed)
    } else {
        0
    }
}

/// [`missed`] as an `i32`, for an `i32` counter (at most `i32::MAX`).
pub fn missed_i32(part: Part) -> i32 {
    i32::try_from(missed(part)).unwrap_or(i32::MAX)
}

/// tt20's `tt20(ticks, true)` for an int timer: `ticks × TPS / 20` rounded up, at least 1. A timer
/// of 0 or less, or one whose part is off, stays as it is (tt20 would turn a 0 into 1).
pub fn ticks(part: Part, ticks: i32) -> i32 {
    if ticks <= 0 || !on(part) {
        return ticks;
    }
    ticks_at(ticks, accurate_tps())
}
/// tt20's `tt20(ticks, true)` for a float timer: `ticks × TPS / 20`, 1 if that is not above 0.
pub fn ticks_f32(part: Part, ticks: f32) -> f32 {
    if ticks <= 0.0 || !on(part) {
        return ticks;
    }
    ticks_f32_at(ticks, accurate_tps())
}
/// tt20's `(long) tt20((double) ticks, true)` for a long timer: `ticks × TPS / 20` cut to a whole
/// tick, at least 1.
pub fn ticks_i64(part: Part, ticks: i64) -> i64 {
    if ticks <= 0 || !on(part) {
        return ticks;
    }
    ticks_i64_at(ticks, accurate_tps())
}
/// tt20's speed-up of an amount per tick, in its float math: `x × 20 / (float) TPS`.
pub fn speed(part: Part, x: f32) -> f32 {
    if !on(part) {
        return x;
    }
    speed_at(x, accurate_tps())
}
/// tt20's `randomTickSpeed`: `(int) (value × 20 / (float) TPS)`.
pub fn random_tick_speed(value: i32) -> i32 {
    if !on(Part::RandomTickSpeed) {
        return value;
    }
    random_tick_speed_at(value, accurate_tps())
}

fn ticks_at(ticks: i32, tps: f64) -> i32 {
    let scaled = (f64::from(ticks) * tps / MAX_TPS).ceil();
    if scaled > 0.0 { scaled as i32 } else { 1 }
}
fn ticks_f32_at(ticks: f32, tps: f64) -> f32 {
    let scaled = (f64::from(ticks) * tps / MAX_TPS) as f32;
    if scaled > 0.0 { scaled } else { 1.0 }
}
fn ticks_i64_at(ticks: i64, tps: f64) -> i64 {
    ((ticks as f64 * tps / MAX_TPS) as i64).max(1)
}
fn speed_at(x: f32, tps: f64) -> f32 {
    x * MAX_TPS as f32 / tps as f32
}
fn random_tick_speed_at(value: i32, tps: f64) -> i32 {
    (value as f32 * MAX_TPS as f32 / tps as f32) as i32
}

/// tt20's `TPSCalculator`: fed the time at the end of every server tick, in milliseconds of a
/// steady clock. The gap between two tick ends, sleep included, is the tick's length.
#[derive(Debug, Default)]
pub struct Meter {
    last: Option<u64>,
    current: Option<u64>,
    history: VecDeque<f64>,
    all_missed: f64,
}

impl Meter {
    pub const fn new() -> Self {
        Self {
            last: None,
            current: None,
            history: VecDeque::new(),
            all_missed: 0.0,
        }
    }

    /// `onTick`, at the end of a server tick: the TPS of the gap just ended goes into the history,
    /// the missed ticks the tick just ended applied are dropped, and the gap's own missed ticks
    /// are added. Then the values the next tick reads are published.
    pub fn tick(&mut self, now_ms: u64) {
        if self.current.is_some() {
            self.last = self.current;
        }
        self.current = Some(now_ms);
        if self.history.len() >= HISTORY {
            self.history.pop_front();
        }
        let tps = self.tps();
        self.history.push_back(tps);
        self.all_missed -= self.all_missed.floor();
        if self.last.is_some() {
            let mspt = match self.mspt() {
                0 => FULL_TICK_MS,
                mspt => mspt,
            };
            let missed = mspt as f64 / FULL_TICK_MS as f64 - 1.0;
            if missed > 0.0 {
                self.all_missed += missed;
            }
        }
        ACCURATE.store(self.accurate().to_bits(), Ordering::Relaxed);
        MISSED.store(self.applicable(), Ordering::Relaxed);
    }

    /// The last gap between two tick ends, in milliseconds (0 before there were two).
    pub fn mspt(&self) -> u64 {
        match (self.last, self.current) {
            (Some(last), Some(current)) => current.saturating_sub(last),
            _ => 0,
        }
    }
    /// The last tick's TPS, 20 at most (20 before there were two ticks).
    pub fn tps(&self) -> f64 {
        match self.mspt() {
            0 => MAX_TPS,
            mspt => (1000.0 / mspt as f64).min(MAX_TPS),
        }
    }
    /// The average TPS of the last 40 ticks (20 before the first).
    pub fn average(&self) -> f64 {
        if self.history.is_empty() {
            return MAX_TPS;
        }
        self.history.iter().sum::<f64>() / self.history.len() as f64
    }
    /// The TPS timers are scaled by: [`Self::average`]. tt20's `getMostAccurateTPS` takes the
    /// lower of that and [`Self::tps`], which lets one slow tick shrink the next tick's timers to a
    /// single tick (instant eating after an autosave), so it is not used.
    pub fn accurate(&self) -> f64 {
        self.average()
    }
    /// The missed ticks not yet applied, with the fraction carried to the next.
    pub fn all_missed(&self) -> f64 {
        self.all_missed
    }
    /// The whole missed ticks the next tick applies.
    pub fn applicable(&self) -> u32 {
        self.all_missed.floor().min(f64::from(u32::MAX)) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_speed_measures_twenty_and_misses_nothing() {
        let mut m = Meter::new();
        for i in 0..100 {
            m.tick(i * 50);
        }
        assert_eq!(m.tps(), 20.0);
        assert_eq!(m.accurate(), 20.0);
        assert_eq!(m.applicable(), 0);
    }

    #[test]
    fn a_slow_tick_is_applied_once_and_its_fraction_carries() {
        let mut m = Meter::new();
        m.tick(0);
        m.tick(50);
        // 125 ms: 1.5 missed ticks.
        m.tick(175);
        assert_eq!(m.mspt(), 125);
        assert_eq!(m.tps(), 8.0);
        assert_eq!(m.applicable(), 1);
        // The next tick drops the applied one and keeps the half.
        m.tick(225);
        assert_eq!(m.applicable(), 0);
        assert!((m.all_missed() - 0.5).abs() < 1e-9);
        m.tick(300);
        // 0.5 + 0.5
        assert_eq!(m.applicable(), 1);
    }

    #[test]
    fn timers_follow_the_40_tick_average() {
        let mut m = Meter::new();
        m.tick(0);
        for i in 1..=10 {
            m.tick(i * 100);
        }
        assert_eq!(m.tps(), 10.0);
        // The first entry (no gap yet) counted 20.
        assert_eq!(m.accurate(), m.average());
        assert!(m.accurate() > 10.0 && m.accurate() < 20.0);
        // A whole history at 10 TPS reads 10.
        for i in 11..=60 {
            m.tick(i * 100);
        }
        assert_eq!(m.accurate(), 10.0);
        // One fast tick moves it only a little.
        m.tick(6_050);
        assert_eq!(m.tps(), 20.0);
        assert!(m.accurate() < 10.5);
    }

    #[test]
    fn one_slow_tick_does_not_shrink_a_timer_to_one_tick() {
        let mut m = Meter::new();
        for i in 0..40 {
            m.tick(i * 50);
        }
        // An autosave: one 2-second tick.
        m.tick(39 * 50 + 2_000);
        // A bite started in the tick after it must still take most of its 32 ticks.
        let bite = ticks_at(32, m.accurate());
        assert!(bite >= 28, "a 32-tick bite right after a slow tick takes {bite} tick(s)");
    }

    #[test]
    fn every_helper_is_vanilla_while_its_part_is_off() {
        assert_eq!(ticks(Part::Eating, 32), 32);
        assert_eq!(ticks_f32(Part::Iframe, 10.0), 10.0);
        assert_eq!(ticks_i64(Part::Warden, 1200), 1200);
        assert_eq!(speed(Part::Bow, 0.5), 0.5);
        assert_eq!(random_tick_speed(3), 3);
        assert_eq!(missed(Part::Pickup), 0);
    }

    #[test]
    fn scaling_follows_tt20s_rounding() {
        // ceil(32 × 12 / 20) = ceil(19.2)
        assert_eq!(ticks_at(32, 12.0), 20);
        assert_eq!(ticks_at(100, 20.0), 100);
        // Never below one tick.
        assert_eq!(ticks_at(1, 0.5), 1);
        assert_eq!(ticks_f32_at(10.0, 12.0), 6.0);
        assert_eq!(ticks_i64_at(1200, 12.0), 720);
        assert_eq!(ticks_i64_at(1200, 0.001), 1);
        assert_eq!(speed_at(0.05, 10.0), 0.1);
        assert_eq!(speed_at(0.05, 20.0), 0.05);
        assert_eq!(random_tick_speed_at(3, 12.0), 5);
        assert_eq!(random_tick_speed_at(3, 20.0), 3);
        assert_eq!(random_tick_speed_at(0, 1.0), 0);
    }
}
