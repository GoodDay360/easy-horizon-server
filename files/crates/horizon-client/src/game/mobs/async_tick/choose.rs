//! Whether a level's mob pass runs its turns ahead or serially: Async times both on the machine it
//! runs on and keeps the faster. Sharing the turns out costs the handing out, the waits at the end
//! and the mod hooks handed back to the server thread, which a slow or busy machine (a Raspberry
//! Pi, cores another program uses) can pay more for than the threads save; the Java mod's cost
//! model only asks whether there is enough work to share, never whether sharing wins.
//!
//! Each level goes through: [`PROBE`] passes in parallel, [`PROBE`] serially, then [`HOLD`] passes
//! in whichever ran faster per mob (parallel only when it wins by [`MARGIN`]), then [`PROBE`]
//! passes of the other mode again, and so on. A hold ends early once the held mode's own average
//! falls behind the other's last one (held parallel: slower than serial; held serial: parallel
//! would win by the margin), so a level whose load changed doesn't wait out the minute. A pass counts only when this choice ran it: a pass
//! serial for another reason (a mod hook, too few turns, the back-off) tells nothing about either
//! mode. The time is the whole mob pass, from its start to its end, the serial loop included.
//!
//! Only the server thread (or a region's thread) takes the lock, outside the helpers' work and
//! never with another lock held; its map holds one entry per level name.
use horizon_client::fast_hash::FxHashMap;
use std::sync::{Mutex, PoisonError};

/// Passes measured in a mode before the two are compared (two seconds at 20 TPS).
const PROBE: u32 = 40;
/// Passes in the chosen mode before the other is measured again (a minute at 20 TPS).
const HOLD: u32 = 1200;
/// How far one pass moves a mode's average.
const SMOOTHING: f64 = 0.1;
/// Parallel must take at most this share of the serial time per mob to be chosen.
const MARGIN: f64 = 0.95;

/// How a pass runs its turns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum Mode {
    Parallel,
    Serial,
}

impl Mode {
    fn other(self) -> Self {
        match self {
            Self::Parallel => Self::Serial,
            Self::Serial => Self::Parallel,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Measuring this mode, for this many more passes.
    Measure(Mode, u32),
    /// Running the faster mode, for this many more passes.
    Hold(Mode, u32),
}

#[derive(Clone, Copy, Debug)]
struct Level {
    phase: Phase,
    /// Nanoseconds per mob, smoothed, of each mode's passes.
    parallel: Option<f64>,
    serial: Option<f64>,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            phase: Phase::Measure(Mode::Parallel, PROBE),
            parallel: None,
            serial: None,
        }
    }
}

impl Level {
    fn mode(&self) -> Mode {
        match self.phase {
            Phase::Measure(mode, _) | Phase::Hold(mode, _) => mode,
        }
    }

    fn faster(&self) -> Mode {
        match (self.parallel, self.serial) {
            (Some(p), Some(s)) if p <= s * MARGIN => Mode::Parallel,
            (Some(_), Some(_)) => Mode::Serial,
            // Never measured one of them: keep the mode that has numbers.
            (Some(_), None) => Mode::Parallel,
            _ => Mode::Serial,
        }
    }

    fn note(&mut self, mode: Mode, nanos_per_mob: f64) {
        // The first pass after a switch pays for the switch (a serial pass frees the copies the
        // parallel ones left): it moves the phase on but not the average.
        let first = matches!(
            self.phase,
            Phase::Measure(m, PROBE) | Phase::Hold(m, HOLD) if m == mode
        );
        if !first {
            self.record(mode, nanos_per_mob);
        }
        if mode != self.mode() {
            return;
        }
        if let (Phase::Hold(held, _), Some(p), Some(s)) = (self.phase, self.parallel, self.serial) {
            let behind = match held {
                Mode::Parallel => p > s,
                Mode::Serial => p <= s * MARGIN,
            };
            if behind {
                self.phase = Phase::Measure(held.other(), PROBE);
                return;
            }
        }
        self.advance();
    }

    fn record(&mut self, mode: Mode, nanos_per_mob: f64) {
        let slot = match mode {
            Mode::Parallel => &mut self.parallel,
            Mode::Serial => &mut self.serial,
        };
        *slot = Some(match *slot {
            Some(now) => now + (nanos_per_mob - now) * SMOOTHING,
            None => nanos_per_mob,
        });
    }

    fn advance(&mut self) {
        self.phase = match self.phase {
            Phase::Measure(m, left) if left > 1 => Phase::Measure(m, left - 1),
            Phase::Measure(m, _) => {
                let other = m.other();
                let measured = match other {
                    Mode::Parallel => self.parallel.is_some(),
                    Mode::Serial => self.serial.is_some(),
                };
                if measured {
                    Phase::Hold(self.faster(), HOLD)
                } else {
                    Phase::Measure(other, PROBE)
                }
            }
            Phase::Hold(m, left) if left > 1 => Phase::Hold(m, left - 1),
            Phase::Hold(m, _) => Phase::Measure(m.other(), PROBE),
        };
    }
}

static LEVELS: Mutex<Option<FxHashMap<&'static str, Level>>> = Mutex::new(None);

/// Every pass parallel, never timed: `mob_tick_bench`'s `HORIZON_ASYNC_BENCH=parallel` only.
static FORCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(any(test, feature = "mob-tick-bench"))]
pub(in crate::game) fn force_parallel(on: bool) {
    FORCED.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn with<R>(level: &'static str, f: impl FnOnce(&mut Level) -> R) -> R {
    let mut guard = LEVELS.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard
        .get_or_insert_with(FxHashMap::default)
        .entry(level)
        .or_default())
}

/// How `level`'s next pass should run its turns.
pub(in crate::game) fn mode(level: &'static str) -> Mode {
    if FORCED.load(std::sync::atomic::Ordering::Relaxed) {
        return Mode::Parallel;
    }
    with(level, |l| l.mode())
}

/// A pass of `level` that ran in `mode` by this choice took `nanos` for `mobs` mobs.
pub(in crate::game) fn note(level: &'static str, mode: Mode, nanos: u64, mobs: u32) {
    if mobs == 0 {
        return;
    }
    with(level, |l| l.note(mode, nanos as f64 / mobs as f64));
}

/// `level`'s averages, in nanoseconds per mob, and whether it is measuring: for `/async stats`.
pub(in crate::game) fn averages(level: &'static str) -> (Option<f64>, Option<f64>, bool) {
    with(level, |l| {
        (l.parallel, l.serial, matches!(l.phase, Phase::Measure(..)))
    })
}

/// Async off, or its settings reloaded: every level measures again from the start.
pub(in crate::game) fn clear() {
    *LEVELS.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(l: &mut Level, parallel: f64, serial: f64, passes: u32) {
        for _ in 0..passes {
            let mode = l.mode();
            l.note(
                mode,
                match mode {
                    Mode::Parallel => parallel,
                    Mode::Serial => serial,
                },
            );
        }
    }

    #[test]
    fn it_measures_both_then_keeps_the_faster() {
        let mut l = Level::default();
        assert_eq!(l.mode(), Mode::Parallel);
        run(&mut l, 100.0, 200.0, PROBE);
        assert_eq!(l.mode(), Mode::Serial, "then the serial tick is measured");
        run(&mut l, 100.0, 200.0, PROBE);
        assert_eq!(l.phase, Phase::Hold(Mode::Parallel, HOLD));
    }

    #[test]
    fn a_slower_parallel_pass_is_dropped_for_serial_and_tried_again_later() {
        let mut l = Level::default();
        run(&mut l, 300.0, 200.0, 2 * PROBE);
        assert_eq!(l.phase, Phase::Hold(Mode::Serial, HOLD));
        run(&mut l, 300.0, 200.0, HOLD);
        assert_eq!(l.mode(), Mode::Parallel, "after the hold, parallel is measured again");
        // The machine got less busy: parallel wins now.
        run(&mut l, 50.0, 200.0, PROBE);
        assert_eq!(l.phase, Phase::Hold(Mode::Parallel, HOLD));
    }

    #[test]
    fn a_held_mode_that_falls_behind_measures_the_other_again() {
        let mut l = Level::default();
        run(&mut l, 300.0, 200.0, 2 * PROBE);
        assert_eq!(l.phase, Phase::Hold(Mode::Serial, HOLD));
        // The serial passes got slower (more mobs fighting): parallel's 300 now wins by the margin.
        run(&mut l, 300.0, 400.0, 30);
        assert!(
            matches!(l.phase, Phase::Measure(Mode::Parallel, _)),
            "well before the minute is up: {:?}",
            l.phase
        );
        run(&mut l, 300.0, 400.0, PROBE);
        assert!(matches!(l.phase, Phase::Hold(Mode::Parallel, _)));
        // A little noise near the line doesn't end a parallel hold; being slower does.
        run(&mut l, 390.0, 400.0, 50);
        assert!(matches!(l.phase, Phase::Hold(Mode::Parallel, _)));
        run(&mut l, 600.0, 400.0, 30);
        assert!(matches!(l.phase, Phase::Measure(Mode::Serial, _)));
    }

    #[test]
    fn parallel_must_win_by_the_margin() {
        let mut l = Level::default();
        run(&mut l, 198.0, 200.0, 2 * PROBE);
        assert_eq!(l.phase, Phase::Hold(Mode::Serial, HOLD), "1% faster is not enough");
    }

    #[test]
    fn a_pass_in_the_other_mode_updates_its_average_without_moving_the_phase() {
        let mut l = Level::default();
        l.note(Mode::Serial, 500.0);
        assert_eq!(l.phase, Phase::Measure(Mode::Parallel, PROBE));
        assert_eq!(l.serial, Some(500.0));
    }

    #[test]
    fn the_first_pass_after_a_switch_is_not_averaged() {
        let mut l = Level::default();
        l.note(Mode::Parallel, 10_000.0);
        assert_eq!(l.parallel, None, "the switch's own cost");
        assert_eq!(l.phase, Phase::Measure(Mode::Parallel, PROBE - 1));
        l.note(Mode::Parallel, 100.0);
        assert_eq!(l.parallel, Some(100.0));
    }
}
