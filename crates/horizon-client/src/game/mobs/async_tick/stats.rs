//! What `/async stats` reports (Async's `TickStats`): the mobs of each level and how many of them
//! took a parallel turn in the last pass, and, while a recording runs, each type's time per turn.
//!
//! Memory stays bounded: a level and a type are one entry each, a pass replaces its level's
//! counts, and a recording's table is dropped when its report is made. Each pass takes the lock
//! once, after its turns, never while a helper works.
use horizon_client::fast_hash::FxHashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// One level's last pass.
#[derive(Clone, Default)]
pub(in crate::game) struct LevelCounts {
    pub mobs: u32,
    pub parallel: u32,
    /// Turns worked out ahead and thrown away because they asked a mod's hook (the tripwire).
    pub tripped: u32,
    /// Why the pass stayed serial, if it did.
    pub serial: Option<super::mobs::SerialReason>,
    /// The threads the pass ran its turns on; 0 for a serial pass.
    pub threads: usize,
    /// Each type's mobs and how many of them took a parallel turn.
    pub types: FxHashMap<String, (u32, u32)>,
}

/// One type's turns during a recording.
#[derive(Clone, Copy, Default)]
pub(in crate::game) struct TypeTime {
    pub parallel_nanos: u64,
    pub parallel_turns: u64,
    pub serial_nanos: u64,
    pub serial_turns: u64,
}

struct Recording {
    ticks_left: u32,
    ticks: u32,
    top: usize,
    types: FxHashMap<String, TypeTime>,
}

#[derive(Default)]
struct State {
    levels: FxHashMap<&'static str, LevelCounts>,
    recording: Option<Recording>,
    /// The last finished recording's report, kept for `/async stats`.
    report: Option<Vec<String>>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_with(State::default))
}

/// Whether a recording runs: only then do passes time each turn.
pub(in crate::game) fn recording() -> bool {
    with(|s| s.recording.is_some())
}

/// A pass's results for `level`: its counts, the threads it used, and (while recording) the
/// time of each turn by type, `(type, parallel, nanos)`.
pub(in crate::game) fn record_pass(
    level: &'static str,
    mut counts: LevelCounts,
    threads: usize,
    turns: &[(String, bool, u64)],
) {
    with(|s| {
        // Each level's own last pass: a serial one shows 0 threads, not an older pass's.
        counts.threads = threads;
        s.levels.insert(level, counts);
        if let Some(r) = s.recording.as_mut() {
            for (kind, parallel, nanos) in turns {
                let t = r.types.entry(kind.clone()).or_default();
                if *parallel {
                    t.parallel_nanos += nanos;
                    t.parallel_turns += 1;
                } else {
                    t.serial_nanos += nanos;
                    t.serial_turns += 1;
                }
            }
        }
    });
}

/// The end of a server tick: counts a recording down and makes its report when it is over.
pub(in crate::game) fn server_tick() {
    let done = with(|s| {
        let r = s.recording.as_mut()?;
        r.ticks_left = r.ticks_left.saturating_sub(1);
        if r.ticks_left > 0 {
            return None;
        }
        let r = s.recording.take()?;
        let lines = report_lines(&r);
        s.report = Some(lines.clone());
        Some(lines)
    });
    if let Some(lines) = done {
        for line in lines {
            log::info!("{line}");
        }
    }
}

/// `/async stats entity <top> <ticks>`: starts recording; false when one already runs.
pub(in crate::game) fn start_recording(top: usize, ticks: u32) -> bool {
    with(|s| {
        if s.recording.is_some() {
            return false;
        }
        s.recording = Some(Recording {
            ticks_left: ticks.max(1),
            ticks: ticks.max(1),
            top: top.max(1),
            types: FxHashMap::default(),
        });
        true
    })
}

fn report_lines(r: &Recording) -> Vec<String> {
    let mut rows: Vec<(&String, &TypeTime)> = r.types.iter().collect();
    rows.sort_by(|a, b| {
        let total = |t: &TypeTime| t.parallel_nanos + t.serial_nanos;
        total(b.1).cmp(&total(a.1)).then_with(|| a.0.cmp(b.0))
    });
    let ticks = f64::from(r.ticks);
    let mut lines = vec![format!(
        "Async: mob turn time by type over {} ticks (ms per tick, parallel / serial):",
        r.ticks
    )];
    for (kind, t) in rows.into_iter().take(r.top) {
        let ms = |nanos: u64| Duration::from_nanos(nanos).as_secs_f64() * 1000.0 / ticks;
        lines.push(format!(
            "  {kind}: {:.3} / {:.3} ms ({} / {} turns)",
            ms(t.parallel_nanos),
            ms(t.serial_nanos),
            t.parallel_turns,
            t.serial_turns
        ));
    }
    if lines.len() == 1 {
        lines.push("  no mob ticked".into());
    }
    lines
}

/// A copy of what the commands report: each level's last pass, the threads, the last report,
/// and whether a recording runs.
pub(in crate::game) fn snapshot() -> (
    Vec<(&'static str, LevelCounts)>,
    usize,
    Option<Vec<String>>,
    bool,
) {
    with(|s| {
        let mut levels: Vec<_> = s.levels.iter().map(|(k, v)| (*k, v.clone())).collect();
        levels.sort_by_key(|(k, _)| *k);
        let threads = levels.iter().map(|(_, c)| c.threads).max().unwrap_or(0);
        (levels, threads, s.report.clone(), s.recording.is_some())
    })
}

/// Async off: the per-level counts go (they would only grow stale).
pub(in crate::game) fn clear_levels() {
    with(|s| s.levels.clear());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_reports_once_and_then_stops() {
        // The state is process-wide: this test owns it while it runs.
        *STATE.lock().unwrap() = None;
        assert!(start_recording(5, 2));
        assert!(!start_recording(5, 2));
        record_pass(
            "minecraft:overworld",
            LevelCounts::default(),
            3,
            &[("minecraft:villager".into(), true, 2_000_000)],
        );
        server_tick();
        assert!(recording());
        server_tick();
        assert!(!recording());
        let (_, threads, report, running) = snapshot();
        assert_eq!(threads, 3);
        assert!(!running);
        let report = report.unwrap();
        assert!(report[1].contains("minecraft:villager: 1.000 / 0.000 ms"));
    }
}
