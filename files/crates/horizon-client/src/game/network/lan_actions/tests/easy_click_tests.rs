//! easy-horizon: a guest's chest drag, chest shift-click, chest pick-up and place, inventory
//! shift-craft and crafting-table shift-craft, with a server tick between clicks. Each runs in a
//! process of its own, once with `[async]`, `[tt20]` and `[server_core_optimize]` off and once with
//! the server's defaults (all on), so the fork's settings are the only difference.

use crate::game::Game;
use horizon_client::chunk::Chunk;
use horizon_client::items::ItemStack;
use horizon_protocol::packets::play::{ContainerClick, Serverbound};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Clicks go into the guest's inbox and the server's tick reads them (`Hub::process_inbox`), as a
/// connected player's do; otherwise they go straight to the game's handler.
static WIRE: AtomicBool = AtomicBool::new(false);
/// Packets still in the inbox after the tick that should have read them.
static STUCK: AtomicUsize = AtomicUsize::new(0);

const CHEST: (i32, i32, i32) = (1, 64, 1);
const TABLE: [i32; 3] = [4, 64, 1];
const PICKUP: i32 = 0;
const QUICK_MOVE: i32 = 1;
const QUICK_CRAFT: i32 = 5;

/// The three sections off, as a server.toml in the case's own folder says.
const ALL_OFF: &str =
    "[async]\nenable = false\n[tt20]\nenable = false\n[server_core_optimize]\nenable = false\n";

/// Loads the fork's settings from the working folder's server.toml as the dedicated server's
/// startup does (no file: every default, all on).
fn load_settings(off: bool) {
    if off {
        std::fs::write("server.toml", ALL_OFF).unwrap();
    }
    crate::game::async_tick::load_from_server_toml();
    crate::game::tt20::load_from_server_toml();
    crate::game::server_core::load_from_server_toml();
    assert_eq!(
        horizon_core::tt20::on(horizon_core::tt20::Part::Pickup),
        !off,
        "tt20 state"
    );
}

/// One server tick's worth of the fork's hooks: tt20's meter after a slow tick (100 ms, so
/// 10 TPS and missed ticks), the LAN host's tick, and a mob pass (Async's).
fn tick(game: &mut Game<'_>) {
    std::thread::sleep(std::time::Duration::from_millis(100));
    crate::game::tt20::on_tick();
    game.world.game_time += 1;
    game.tick_lan(false);
    game.tick_mobs().unwrap();
}

fn click(game: &mut Game<'_>, container: i32, slot: i16, button: i8, input: i32) {
    let state = game
        .lan
        .as_ref()
        .unwrap()
        .hub
        .guest(12)
        .and_then(|g| {
            g.menu
                .as_ref()
                .filter(|m| m.window == container)
                .map(|m| m.state)
        })
        .unwrap_or(0);
    send(
        game,
        Serverbound::ContainerClick(ContainerClick {
            container,
            state,
            slot,
            button,
            input,
            changed: Vec::new(),
            carried: None,
        }),
    );
}

/// `packet` from guest 12, then a tick.
fn send(game: &mut Game<'_>, packet: Serverbound) {
    if WIRE.load(Ordering::Relaxed) {
        let host = game.lan.as_mut().unwrap();
        host.hub.update_guest(12, |g| {
            g.inbox
                .push_back(horizon_client::lan::guest::InboxItem::Packet(packet, None))
        });
        tick(game);
        let left = game
            .lan
            .as_ref()
            .unwrap()
            .hub
            .guest(12)
            .unwrap()
            .inbox
            .len();
        if left > 0 {
            eprintln!("{left} packet(s) still in the inbox after a tick");
            STUCK.fetch_add(left, Ordering::Relaxed);
        }
    } else {
        game.lan_guest_packet(12, packet);
        tick(game);
    }
}

fn guest_count(game: &Game<'_>, item: &str) -> u32 {
    let guest = game.lan.as_ref().unwrap().hub.guest(12).unwrap();
    guest
        .inventory
        .iter()
        .flatten()
        .filter(|s| &*s.item == item)
        .map(|s| s.count)
        .sum()
}

fn carried(game: &Game<'_>) -> Option<(String, u32)> {
    let guest = game.lan.as_ref().unwrap().hub.guest(12).unwrap();
    guest
        .carried
        .as_ref()
        .map(|s| (s.item.to_string(), s.count))
}

fn chest_counts(game: &Game<'_>) -> Vec<u32> {
    game.world.block_entities.get(&CHEST).unwrap().slots()[..4]
        .iter()
        .map(|s| s.as_ref().map_or(0, |s| s.count))
        .collect()
}

/// How many `item` the chests at `positions` hold.
fn chest_total(game: &Game<'_>, positions: &[(i32, i32, i32)], item: &str) -> u32 {
    positions
        .iter()
        .filter_map(|pos| game.world.block_entities.get(pos))
        .flat_map(|be| {
            be.slots()
                .iter()
                .flatten()
                .filter(|s| &*s.item == item)
                .map(|s| s.count)
        })
        .sum()
}

fn set_up(game: &mut Game<'_>) {
    game.build_registries();
    game.set_allow_commands(true);
    for x in -1..=1 {
        for z in -1..=1 {
            game.world
                .chunks
                .insert((x, z), Arc::new(Chunk::empty(x, z)));
        }
    }
    assert!(game.run_command("fill -8 63 -8 8 63 8 stone"));
    assert!(game.run_command(&format!(
        "setblock {} {} {} chest",
        CHEST.0, CHEST.1, CHEST.2
    )));
    assert!(game.run_command(&format!(
        "setblock {} {} {} crafting_table",
        TABLE[0], TABLE[1], TABLE[2]
    )));
    let host = game.lan.as_mut().unwrap();
    host.hub
        .update_guest(12, |guest| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::mem::forget(rx);
            guest.sender = horizon_client::lan::PlayerSender::new(tx, Arc::default());
            guest.loaded = true;
            guest.game_mode = 0;
            guest.inventory.fill(None);
            guest.carried = None;
        })
        .unwrap();
}

fn open_chest(game: &mut Game<'_>) -> i32 {
    assert!(game.lan_open_container(12, CHEST), "chest opens");
    let host = game.lan.as_ref().unwrap();
    host.hub.guest(12).unwrap().menu.as_ref().unwrap().window
}

fn close(game: &mut Game<'_>, window: i32) {
    send(
        game,
        Serverbound::ContainerClose(horizon_protocol::packets::play::ContainerClose {
            container: window,
        }),
    );
}

/// Records a failed check instead of stopping, so every step reports.
macro_rules! check_eq {
    ($bad:ident, $a:expr, $b:expr, $msg:expr) => {{
        let (a, b) = ($a, $b);
        if a != b {
            $bad.push(format!("{}: got {:?}, expected {:?}", $msg, a, b));
        }
    }};
}
macro_rules! check {
    ($bad:ident, $cond:expr, $($msg:tt)+) => {{
        if !$cond {
            $bad.push(format!($($msg)+));
        }
    }};
}

fn run(off: bool) {
    load_settings(off);
    STUCK.store(0, Ordering::Relaxed);
    let mut bad: Vec<String> = Vec::new();
    crate::game::native_guest_turn_tests::with_guests(|game| {
        set_up(game);
        tick(game);

        // 1. Drag 8 stone over the chest's first three slots: 2 each, 2 left on the cursor.
        let window = open_chest(game);
        game.lan.as_mut().unwrap().hub.update_guest(12, |g| {
            g.carried = Some(ItemStack::new("minecraft:stone", 8));
        });
        click(game, window, -999, 0, QUICK_CRAFT);
        for slot in 0..3 {
            click(game, window, slot, 1, QUICK_CRAFT);
        }
        click(game, window, -999, 2, QUICK_CRAFT);
        check_eq!(bad, chest_counts(game), [2, 2, 2, 0], "drag: chest slots");
        check_eq!(
            bad,
            carried(game),
            Some(("minecraft:stone".into(), 2)),
            "drag: cursor"
        );

        // 2. Shift-click 10 dirt out of the chest into the inventory.
        game.lan
            .as_mut()
            .unwrap()
            .hub
            .update_guest(12, |g| g.carried = None);
        game.world
            .block_entities
            .get_mut(&CHEST)
            .unwrap()
            .slots_mut()[3] = Some(ItemStack::new("minecraft:dirt", 10));
        click(game, window, 3, 0, QUICK_MOVE);
        check_eq!(bad, chest_counts(game)[3], 0, "shift-click: chest slot");
        check_eq!(
            bad,
            guest_count(game, "minecraft:dirt"),
            10,
            "shift-click: inventory"
        );

        // 3. Pick the chest's stone up from slot 0 and put it in the first inventory slot (27).
        click(game, window, 0, 0, PICKUP);
        check_eq!(
            bad,
            carried(game),
            Some(("minecraft:stone".into(), 2)),
            "pickup: cursor"
        );
        click(game, window, 27, 0, PICKUP);
        check_eq!(bad, carried(game), None, "place: cursor");
        check_eq!(bad, chest_counts(game)[0], 0, "place: chest slot");
        check_eq!(
            bad,
            guest_count(game, "minecraft:stone"),
            2,
            "place: inventory"
        );

        // 3b. Full stacks, both ways. The chest's window: 0..=26 the chest, 27..=53 the
        // inventory's main slots (inventory 9..=35), 54..=62 the hotbar (inventory 0..=8).
        let empty_all = |game: &mut Game<'_>| {
            game.world
                .block_entities
                .get_mut(&CHEST)
                .unwrap()
                .slots_mut()
                .fill(None);
            game.lan.as_mut().unwrap().hub.update_guest(12, |g| {
                g.inventory.fill(None);
                g.carried = None;
            });
        };
        empty_all(game);
        game.world
            .block_entities
            .get_mut(&CHEST)
            .unwrap()
            .slots_mut()[4] = Some(ItemStack::new("minecraft:cobblestone", 64));
        click(game, window, 4, 0, QUICK_MOVE);
        check_eq!(
            bad,
            chest_total(game, &[CHEST], "minecraft:cobblestone"),
            0,
            "64 out of the chest: chest"
        );
        check_eq!(
            bad,
            guest_count(game, "minecraft:cobblestone"),
            64,
            "64 out of the chest: inventory"
        );
        let hotbar_end = game.lan.as_ref().unwrap().hub.guest(12).unwrap().inventory[8].clone();
        check_eq!(
            bad,
            hotbar_end,
            Some(ItemStack::new("minecraft:cobblestone", 64)),
            "64 out of the chest: lands in the last hotbar slot"
        );

        game.lan.as_mut().unwrap().hub.update_guest(12, |g| {
            g.inventory[9] = Some(ItemStack::new("minecraft:stone", 64));
        });
        click(game, window, 27, 0, QUICK_MOVE);
        check_eq!(
            bad,
            chest_total(game, &[CHEST], "minecraft:stone"),
            64,
            "64 from the main inventory: chest"
        );
        check_eq!(
            bad,
            guest_count(game, "minecraft:stone"),
            0,
            "64 from the main inventory: inventory"
        );

        game.lan.as_mut().unwrap().hub.update_guest(12, |g| {
            g.inventory[0] = Some(ItemStack::new("minecraft:oak_planks", 64));
        });
        click(game, window, 54, 0, QUICK_MOVE);
        check_eq!(
            bad,
            chest_total(game, &[CHEST], "minecraft:oak_planks"),
            64,
            "64 from the hotbar: chest"
        );
        check_eq!(
            bad,
            guest_count(game, "minecraft:oak_planks"),
            0,
            "64 from the hotbar: inventory"
        );

        // Merging: 32 dirt into a chest holding 40 dirt in slot 20: slot 20 fills to 64, 8 go to the
        // first empty slot.
        game.world
            .block_entities
            .get_mut(&CHEST)
            .unwrap()
            .slots_mut()[20] = Some(ItemStack::new("minecraft:dirt", 40));
        game.lan.as_mut().unwrap().hub.update_guest(12, |g| {
            g.inventory[10] = Some(ItemStack::new("minecraft:dirt", 32));
        });
        click(game, window, 28, 0, QUICK_MOVE);
        let slot20 = game.world.block_entities.get(&CHEST).unwrap().slots()[20].clone();
        check_eq!(
            bad,
            slot20,
            Some(ItemStack::new("minecraft:dirt", 64)),
            "merge: slot 20 fills"
        );
        check_eq!(
            bad,
            chest_total(game, &[CHEST], "minecraft:dirt"),
            72,
            "merge: chest dirt"
        );
        check_eq!(
            bad,
            guest_count(game, "minecraft:dirt"),
            0,
            "merge: inventory dirt"
        );
        close(game, window);

        // 3c. A double chest (54 slots): 64 stone out of its second half, 64 cobblestone in.
        let other = (CHEST.0 + 1, CHEST.1, CHEST.2);
        assert!(game.run_command(&format!(
            "setblock {} {} {} chest[facing=north,type=left]",
            CHEST.0, CHEST.1, CHEST.2
        )));
        assert!(game.run_command(&format!(
            "setblock {} {} {} chest[facing=north,type=right]",
            other.0, other.1, other.2
        )));
        game.lan.as_mut().unwrap().hub.update_guest(12, |g| {
            g.inventory.fill(None);
            g.inventory[9] = Some(ItemStack::new("minecraft:cobblestone", 64));
        });
        let double = open_chest(game);
        let size = game
            .lan
            .as_ref()
            .unwrap()
            .hub
            .guest(12)
            .unwrap()
            .menu
            .as_ref()
            .unwrap()
            .slot_count();
        check_eq!(
            bad,
            size,
            90,
            "double chest: 54 slots and the inventory's 36"
        );
        for pos in [CHEST, other] {
            game.world
                .block_entities
                .get_mut(&pos)
                .unwrap()
                .slots_mut()
                .fill(None);
        }
        game.world
            .block_entities
            .get_mut(&other)
            .unwrap()
            .slots_mut()[13] = Some(ItemStack::new("minecraft:stone", 64));
        game.world
            .block_entities
            .get_mut(&CHEST)
            .unwrap()
            .slots_mut()[13] = Some(ItemStack::new("minecraft:stone", 64));
        // Its window: 0..=53 the chest, 54..=80 the main inventory, 81..=89 the hotbar.
        click(game, double, 40, 0, QUICK_MOVE);
        check_eq!(
            bad,
            chest_total(game, &[CHEST, other], "minecraft:stone"),
            64,
            "double chest, 64 out: chest"
        );
        check_eq!(
            bad,
            guest_count(game, "minecraft:stone"),
            64,
            "double chest, 64 out: inventory"
        );
        click(game, double, 54, 0, QUICK_MOVE);
        check_eq!(
            bad,
            chest_total(game, &[CHEST, other], "minecraft:cobblestone"),
            64,
            "double chest, 64 in: chest"
        );
        check_eq!(
            bad,
            guest_count(game, "minecraft:cobblestone"),
            0,
            "double chest, 64 in: inventory"
        );
        close(game, double);

        // 4. Inventory 2x2: 2 oak logs in the grid, shift-click the result: 8 planks.
        game.lan.as_mut().unwrap().hub.update_guest(12, |g| {
            g.inventory.fill(None);
            g.carried = Some(ItemStack::new("minecraft:oak_log", 2));
        });
        click(game, 0, 1, 0, PICKUP);
        check_eq!(bad, carried(game), None, "2x2: logs placed");
        click(game, 0, 0, 0, QUICK_MOVE);
        check_eq!(
            bad,
            guest_count(game, "minecraft:oak_planks"),
            8,
            "2x2 shift-craft: planks"
        );
        let grid = game
            .lan
            .as_ref()
            .unwrap()
            .hub
            .guest(12)
            .unwrap()
            .craft_grid
            .clone();
        check!(
            bad,
            grid.iter().all(Option::is_none),
            "2x2 shift-craft: grid used up {grid:?}"
        );

        // 5. Crafting table: 3 oak logs in the hotbar's first slot (the table's slot 37), picked up,
        // put in the grid's first slot, then the result shift-clicked: 12 planks.
        game.lan.as_mut().unwrap().hub.update_guest(12, |g| {
            g.inventory.fill(None);
            g.inventory[0] = Some(ItemStack::new("minecraft:oak_log", 3));
            g.carried = None;
        });
        game.lan_open_crafting(12, TABLE);
        tick(game);
        let table = game
            .lan
            .as_ref()
            .unwrap()
            .menus
            .get(&12)
            .and_then(|p| p.crafting.table.as_ref())
            .map(|(window, ..)| *window)
            .expect("crafting table opens");
        let grid_and_result = |game: &Game<'_>| {
            let (_, _, menu, _) = game.lan.as_ref().unwrap().menus[&12]
                .crafting
                .table
                .as_ref()
                .unwrap();
            (menu.slot(0).map(|s| s.count), menu.slot(1).map(|s| s.count))
        };
        click(game, table, 37, 0, PICKUP);
        check_eq!(
            bad,
            carried(game),
            Some(("minecraft:oak_log".into(), 3)),
            "table: logs picked up"
        );
        click(game, table, 1, 0, PICKUP);
        check_eq!(bad, carried(game), None, "table: logs placed");
        check_eq!(
            bad,
            grid_and_result(game),
            (Some(4), Some(3)),
            "table: result and grid"
        );
        click(game, table, 0, 0, QUICK_MOVE);
        check_eq!(
            bad,
            guest_count(game, "minecraft:oak_planks"),
            12,
            "table shift-craft: planks"
        );
        check_eq!(
            bad,
            grid_and_result(game),
            (None, None),
            "table shift-craft: grid used up"
        );
    });
    let stuck = STUCK.load(Ordering::Relaxed);
    if stuck > 0 {
        bad.push(format!("{stuck} packet(s) left unread in the inbox"));
    }
    eprintln!(
        "[{}] failed checks: {bad:#?}",
        if off { "off" } else { "on" }
    );
    assert!(
        bad.is_empty(),
        "{} failed checks: {bad:#?}",
        if off { "off" } else { "on" }
    );
}

#[test]
#[ignore = "daily"]
fn chest_drag_and_shift_craft_work_with_the_fork_settings_off_and_on() {
    const FLAG: &str = "HORIZON_EASY_CLICK_CHILD";
    if crate::game::native_entity_refs::tests::run_fresh_cases(
        "game::lan_actions::easy_click_tests::chest_drag_and_shift_craft_work_with_the_fork_settings_off_and_on",
        FLAG,
        &["off", "on", "off-wire", "on-wire"],
    ) {
        return;
    }
    let case = std::env::var(FLAG).unwrap();
    WIRE.store(case.ends_with("-wire"), Ordering::Relaxed);
    run(case.starts_with("off"));
}
