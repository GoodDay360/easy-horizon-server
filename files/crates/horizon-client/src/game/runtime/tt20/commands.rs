//! `/tt20`, as the tt20 mod has it: `/tt20` (what runs), `tps`, `status`, `toggle` and `reload`.
//! The tree is in `horizon-command` (`tt20_tree.rs`); this runs its leaves. `toggle` is applied at
//! once and saved into `server.toml`'s `[tt20]`.
use super::super::Game;
use horizon_client::command::{CommandError, Context};
use horizon_client::text::Text;
use horizon_server_files::tt20::PARTS;

/// The tt20 release whose behaviour this follows.
const TT20_VERSION: &str = "0.9.4";

const GREEN: u32 = 0x55FF55;
const YELLOW: u32 = 0xFFFF55;
const RED: u32 = 0xFF5555;
const GRAY: u32 = 0xAAAAAA;
const DARK_GRAY: u32 = 0x555555;

fn on_off(on: bool) -> Text {
    if on {
        Text::literal("ON").with_color(GREEN)
    } else {
        Text::literal("OFF").with_color(RED)
    }
}

fn gray(label: &str) -> Text {
    Text::literal(label).with_color(GRAY)
}

/// tt20's `colorizeTPS`: green above 15, yellow above 10, red below, with two decimals.
fn tps(value: f64) -> Text {
    let color = if value > 15.0 {
        GREEN
    } else if value > 10.0 {
        YELLOW
    } else {
        RED
    };
    Text::literal(format!("{value:.2}")).with_color(color)
}

fn fail(e: impl std::fmt::Display) -> CommandError {
    CommandError::new(Text::literal(format!("tt20: {e}")).with_color(RED))
}

fn tps_line(game: &mut Game<'_>, missed: bool) {
    let r = super::reading();
    game.system_message(
        gray("TPS ")
            .append(tps(r.tps))
            .append(gray(" with average "))
            .append(tps(r.average))
            .append(gray(" accurate "))
            .append(tps(r.accurate)),
    );
    if missed {
        game.system_message(
            Text::literal("Missed ticks: ")
                .with_color(DARK_GRAY)
                .append(gray(&format!("{:.4}", r.missed))),
        );
    }
}

/// Runs the `/tt20` leaf `id`.
pub(in crate::game) fn run(game: &mut Game<'_>, id: &str, _ctx: &Context) -> Result<i32, CommandError> {
    match id {
        "tt20.main" => {
            let s = super::settings();
            game.system_message(Text::literal(format!(
                "tt20 is built into this server (tt20 {TT20_VERSION}'s behaviour)"
            )));
            game.system_message(Text::literal(format!("Enabled: {}", s.enable)));
            Ok(1)
        }
        "tt20.tps" => {
            tps_line(game, true);
            Ok(1)
        }
        "tt20.status" => {
            let s = super::settings();
            game.system_message(gray("TT20 enabled: ").append(on_off(s.enable)));
            for (key, _, label) in PARTS {
                game.system_message(gray(&format!("{label}: ")).append(on_off(s.part(key))));
            }
            game.system_message(gray("Vanilla Lagback: ").append(on_off(s.vanilla_lagback)));
            game.system_message(gray("Server watchdog: ").append(on_off(s.server_watchdog)));
            tps_line(game, false);
            let r = super::reading();
            game.system_message(
                Text::literal("MSPT: ")
                    .with_color(DARK_GRAY)
                    .append(gray(&r.mspt.to_string())),
            );
            game.system_message(
                Text::literal("Missed ticks: ")
                    .with_color(DARK_GRAY)
                    .append(gray(&format!("{:.4}", r.missed))),
            );
            Ok(1)
        }
        "tt20.toggle" => {
            let mut now = false;
            super::change(|s| {
                s.enable = !s.enable;
                now = s.enable;
            })
            .map_err(fail)?;
            let word = if now { "enabled" } else { "disabled" };
            game.system_message(Text::literal(format!("TT20 is now {word}")));
            Ok(i32::from(now))
        }
        "tt20.reload" => {
            super::reload().map_err(fail)?;
            game.system_message(Text::literal("Reloaded config"));
            Ok(1)
        }
        _ => Err(fail(format!("unknown command {id}"))),
    }
}
