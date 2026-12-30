//! `/async`, as the Async mod has it: `config toggle|reload|setAsyncEntitySpawn|setAsyncRandomTicks|
//! synchronizedEntities [add|remove]` and `stats [entity [<top> [<ticks>]]]`. The tree is in
//! `horizon-command` (`async_tree.rs`); this runs its leaves. A change is applied at once and
//! saved into `server.toml`'s `[async]`.
//!
//! One difference: Async answers `stats entity <top> <ticks>` to whoever asked once the ticks are
//! over. Here the report goes to the server log when it is ready, and the next `/async stats`
//! shows it.
use super::super::Game;
use super::stats;
use horizon_client::command::{Arg, CommandError, Context};
use horizon_client::text::Text;

const GREEN: u32 = 0x55FF55;
const RED: u32 = 0xFF5555;
const GOLD: u32 = 0xFFAA00;

fn on_off(on: bool) -> Text {
    if on {
        Text::literal("on").with_color(GREEN)
    } else {
        Text::literal("off").with_color(RED)
    }
}

fn line(label: &str, value: Text) -> Text {
    Text::literal(label).append(value)
}

fn fail(e: impl std::fmt::Display) -> CommandError {
    CommandError::new(Text::literal(format!("Async: {e}")).with_color(RED))
}

/// Runs the `/async` leaf `id`.
pub(in crate::game) fn run(game: &mut Game<'_>, id: &str, ctx: &Context) -> Result<i32, CommandError> {
    match id {
        "async.config.toggle" => {
            let mut now = false;
            super::change(|s| {
                s.enable = !s.enable;
                now = s.enable;
            })
            .map_err(fail)?;
            // A level that backed off tries again at once, on or off.
            super::mobs::clear_backoff();
            if !now {
                stats::clear_levels();
            }
            game.system_message(line("Async is now ", on_off(now)));
            Ok(i32::from(now))
        }
        "async.config.reload" => {
            super::reload().map_err(fail)?;
            super::mobs::clear_backoff();
            game.system_message(Text::literal("Async: server.toml [async] reloaded"));
            if !super::enabled() {
                stats::clear_levels();
            }
            Ok(1)
        }
        "async.config.spawn" | "async.config.random_ticks" => {
            let spawn = id == "async.config.spawn";
            let name = if spawn { "Async spawn" } else { "Async random ticks" };
            match ctx.get("value") {
                Some(Arg::Bool(value)) => {
                    let value = *value;
                    super::change(|s| {
                        if spawn {
                            s.async_spawn = value;
                        } else {
                            s.async_random_ticks = value;
                        }
                    })
                    .map_err(fail)?;
                    game.system_message(line(&format!("{name} is now "), on_off(value)));
                    Ok(i32::from(value))
                }
                _ => {
                    let s = super::settings();
                    let value = if spawn { s.async_spawn } else { s.async_random_ticks };
                    game.system_message(line(&format!("{name}: "), on_off(value)));
                    Ok(i32::from(value))
                }
            }
        }
        "async.config.sync.list" => {
            let s = super::settings();
            if s.synchronized_entities.is_empty() {
                game.system_message(Text::literal("Async: no synchronized entities"));
            } else {
                game.system_message(Text::literal(format!(
                    "Async: synchronized entities ({}): {}",
                    s.synchronized_entities.len(),
                    s.synchronized_entities.join(", ")
                )));
            }
            Ok(s.synchronized_entities.len() as i32)
        }
        "async.config.sync.add" | "async.config.sync.remove" => {
            let add = id == "async.config.sync.add";
            let Some(Arg::Str(entry)) = ctx.get("entity") else {
                return Err(fail("an entity id or namespace:* is needed"));
            };
            let entry = entry.trim().to_owned();
            if !horizon_server_files::async_tick::valid_entry(&entry) {
                return Err(fail(format!(
                    "\"{entry}\" is not an entity id (namespace:path) or a namespace (namespace:*)"
                )));
            }
            let mut changed = false;
            super::change(|s| {
                let list = &mut s.synchronized_entities;
                let at = list.iter().position(|e| *e == entry);
                match (add, at) {
                    (true, None) => {
                        list.push(entry.clone());
                        changed = true;
                    }
                    (false, Some(i)) => {
                        list.remove(i);
                        changed = true;
                    }
                    _ => {}
                }
            })
            .map_err(fail)?;
            let message = match (add, changed) {
                (true, true) => format!("Async: {entry} now ticks on the main thread"),
                (true, false) => format!("Async: {entry} is already synchronized"),
                (false, true) => format!("Async: {entry} may tick in parallel again"),
                (false, false) => format!("Async: {entry} was not synchronized"),
            };
            game.system_message(Text::literal(message));
            Ok(i32::from(changed))
        }
        "async.stats" => {
            let s = super::settings();
            let (levels, threads, report, recording) = stats::snapshot();
            let mobs: u32 = levels.iter().map(|(_, c)| c.mobs).sum();
            let parallel: u32 = levels.iter().map(|(_, c)| c.parallel).sum();
            game.system_message(Text::literal("Async stats").with_color(GOLD));
            game.system_message(line("  Async: ", on_off(s.enable)));
            game.system_message(line("  Async spawn: ", on_off(s.async_spawn)));
            game.system_message(line("  Async random ticks: ", on_off(s.async_random_ticks)));
            game.system_message(Text::literal(format!(
                "  Mobs: {mobs} ({parallel} ticked in parallel last tick)"
            )));
            game.system_message(Text::literal(format!(
                "  Threads: {} configured, {threads} in the last pass",
                super::threads()
            )));
            // Each level's last pass: why it stayed serial, or how many turns ahead a mod's hook
            // sent back to the serial loop.
            for (level, counts) in &levels {
                if let Some(reason) = counts.serial {
                    game.system_message(Text::literal(format!(
                        "  {level}: serial, {}",
                        reason.describe()
                    )));
                } else if counts.tripped > 0 {
                    game.system_message(Text::literal(format!(
                        "  {level}: {} turns redone serially (they reached a mod's hook)",
                        counts.tripped
                    )));
                }
            }
            report_tail(game, report, recording);
            Ok(mobs as i32)
        }
        "async.stats.entity" => {
            let top = match ctx.get("top") {
                Some(Arg::Int(n)) => Some((*n).clamp(1, 100) as usize),
                _ => None,
            };
            if let (Some(top), Some(Arg::Int(ticks))) = (top, ctx.get("ticks")) {
                let ticks = (*ticks).max(1) as u32;
                if !stats::start_recording(top, ticks) {
                    return Err(fail("a recording already runs"));
                }
                game.system_message(Text::literal(format!(
                    "Async: recording mob turn times for {ticks} ticks; the report goes to the server log and to the next /async stats"
                )));
                return Ok(1);
            }
            let (levels, _, report, recording) = stats::snapshot();
            game.system_message(Text::literal("Async entity stats").with_color(GOLD));
            let mut total = 0;
            for (level, counts) in &levels {
                total += counts.mobs;
                game.system_message(Text::literal(format!(
                    "  {level}: {} mobs, {} in parallel, {} redone serially",
                    counts.mobs, counts.parallel, counts.tripped
                )));
            }
            if levels.is_empty() {
                game.system_message(Text::literal(
                    "  no pass counted yet (Async is off, or no level ticked)",
                ));
            }
            if let Some(top) = top {
                let mut types: Vec<(String, (u32, u32))> = Vec::new();
                for (_, counts) in &levels {
                    for (kind, &(n, p)) in &counts.types {
                        match types.iter_mut().find(|(k, _)| k == kind) {
                            Some((_, c)) => {
                                c.0 += n;
                                c.1 += p;
                            }
                            None => types.push((kind.clone(), (n, p))),
                        }
                    }
                }
                types.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
                for (kind, (n, p)) in types.into_iter().take(top) {
                    let how = if p == 0 {
                        "sync".to_owned()
                    } else if p == n {
                        "async".to_owned()
                    } else {
                        format!("async {p}/{n}")
                    };
                    game.system_message(Text::literal(format!("  {kind}: {n} ({how})")));
                }
            }
            report_tail(game, report, recording);
            Ok(total as i32)
        }
        _ => Err(fail(format!("unknown command {id}"))),
    }
}

fn report_tail(game: &mut Game<'_>, report: Option<Vec<String>>, recording: bool) {
    if recording {
        game.system_message(Text::literal("  a recording is running"));
    }
    if let Some(lines) = report {
        for l in lines {
            game.system_message(Text::literal(l));
        }
    }
}
