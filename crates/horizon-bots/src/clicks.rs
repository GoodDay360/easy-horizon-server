//! `--behaviour clicks` / `clicks-survival`: one bot places a chest and a crafting table in the air beside
//! it, then clicks in them as a player does, one packet a tick: a drag of 8 stone over three chest slots,
//! shift-clicks of dirt into the chest and back, a shift-craft of oak planks on the table and one in the
//! inventory's 2x2 grid. It reads the slots the server sends back and prints one JSON line,
//! `{"clicks": {...}}`, with each check and whether the server's slots matched it.
//!
//! `clicks` stays in creative (the server must give it creative mode, as for `build`); `clicks-survival`
//! gets its items in creative, then runs `/gamemode survival` (it must be an operator) and clicks in
//! survival, as most players do. Either way the server needs `allow-flight`: the bot holds its height.
use horizon_protocol::{
    buf::Reader,
    ids,
    item::Stack,
    packets::play::{self, Serverbound},
};
use serde_json::json;
use std::{collections::HashMap, sync::Mutex};

/// Item ids of the pinned version (26.4.1's item registry, `registries.json`).
const STONE: i32 = 1;
const DIRT: i32 = 67;
const COBBLESTONE: i32 = 74;
const OAK_PLANKS: i32 = 75;
const OAK_LOG: i32 = 175;
const CHEST: i32 = 416;
const CRAFTING_TABLE: i32 = 417;

/// ContainerInput.
const PICKUP: i32 = 0;
const QUICK_MOVE: i32 = 1;
const QUICK_CRAFT: i32 = 5;

/// What the server has said of the bot's menus.
#[derive(Default)]
pub struct Seen(Mutex<View>);

#[derive(Default, Clone)]
struct View {
    /// Each window's state id and slots, (item, count).
    windows: HashMap<i32, (i32, Vec<Option<(i32, i32)>>)>,
    cursor: Option<(i32, i32)>,
    /// The window the server opened last, until the bot takes it.
    opened: Option<i32>,
    /// Windows the server closed.
    closed: Vec<i32>,
}

fn short(stack: &Option<Stack>) -> Option<(i32, i32)> {
    stack.as_ref().map(|s| (s.item, s.count))
}

impl Seen {
    /// A play packet from the server.
    pub fn packet(&self, id: i32, body: &[u8]) {
        use ids::play::clientbound as cb;
        if ![
            cb::OPEN_SCREEN,
            cb::CONTAINER_SET_CONTENT,
            cb::CONTAINER_SET_SLOT,
            cb::SET_CURSOR_ITEM,
            cb::SET_PLAYER_INVENTORY,
            cb::CONTAINER_CLOSE,
        ]
        .contains(&id)
        {
            return;
        }
        let mut v = super::lock(&self.0);
        if id == cb::OPEN_SCREEN {
            if let Ok(window) = Reader::new(body).varint() {
                v.opened = Some(window);
            }
            return;
        }
        match play::Clientbound::decode(id, body) {
            Ok(play::Clientbound::ContainerSetContent(p)) => {
                let items = p.items.iter().map(short).collect();
                v.windows.insert(p.container, (p.state, items));
                v.cursor = short(&p.carried);
            }
            Ok(play::Clientbound::ContainerSetSlot(p)) => {
                if p.container == -1 {
                    v.cursor = short(&p.item);
                } else if let Some((state, slots)) = v.windows.get_mut(&p.container) {
                    *state = p.state;
                    if let Some(slot) = usize::try_from(p.slot).ok().and_then(|s| slots.get_mut(s))
                    {
                        *slot = short(&p.item);
                    }
                }
            }
            Ok(play::Clientbound::SetCursorItem(p)) => v.cursor = short(&p.item),
            Ok(play::Clientbound::SetPlayerInventory(p)) => {
                // The inventory's index in window 0: the hotbar is 36..=44, the rest 9..=35 alike.
                let slot = match p.slot {
                    s @ 0..=8 => s + 36,
                    s @ 9..=35 => s,
                    _ => return,
                };
                if let Some((_, slots)) = v.windows.get_mut(&0)
                    && let Some(s) = slots.get_mut(slot as usize)
                {
                    *s = short(&p.item);
                }
            }
            Ok(play::Clientbound::ContainerClose(p)) => v.closed.push(p.container),
            Ok(_) => {}
            Err(e) => eprintln!("clicks: packet {id} did not decode: {e}"),
        }
    }
}

/// One step of the script.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// `/clear`: a bot that joined before has its saved inventory back.
    Clear,
    Setup,
    Survival,
    OpenChest,
    OpenTable,
    InventoryWindow,
    /// A click in the window the step before opened (or window 0).
    Click(i16, i8, i32),
    Close,
    /// A shift-click on the chest slot holding the cobblestone.
    StackBack,
    Check(Check),
    Report,
}

#[derive(Clone, Copy, Debug)]
enum Check {
    Drag,
    StoneBack,
    DirtIn,
    DirtOut,
    StackIn,
    StackOut,
    TableCursor,
    TableResult,
    TableShiftCraft,
    InvCursor,
    InvResult,
    InvShiftCraft,
}

pub struct MenuClicker {
    survival: bool,
    steps: Vec<Step>,
    next: usize,
    wait: u64,
    window: i32,
    at: Option<[i32; 3]>,
    checks: Vec<serde_json::Value>,
    pub done: bool,
}

impl MenuClicker {
    pub fn new(survival: bool) -> Self {
        use Step::*;
        let mut steps = vec![Clear, Setup];
        if survival {
            steps.push(Survival);
        }
        steps.extend([
            OpenChest,
            // The chest's window: 0..=26 the chest, 27..=53 the inventory, 54..=62 the hotbar.
            Click(56, 0, PICKUP),
            Click(-999, 0, QUICK_CRAFT),
            Click(0, 1, QUICK_CRAFT),
            Click(1, 1, QUICK_CRAFT),
            Click(2, 1, QUICK_CRAFT),
            Click(-999, 2, QUICK_CRAFT),
            Check(self::Check::Drag),
            Click(56, 0, PICKUP),
            Check(self::Check::StoneBack),
            Click(57, 0, QUICK_MOVE),
            Check(self::Check::DirtIn),
            Click(3, 0, QUICK_MOVE),
            Check(self::Check::DirtOut),
            // A full stack: 64 cobblestone from the hotbar's seventh slot (60) into the chest, and back.
            Click(60, 0, QUICK_MOVE),
            Check(self::Check::StackIn),
            StackBack,
            Check(self::Check::StackOut),
            Close,
            OpenTable,
            // The table's window: 0 the result, 1..=9 the grid, 10..=36 the inventory, 37..=45 the hotbar.
            Click(42, 0, PICKUP),
            Check(self::Check::TableCursor),
            Click(1, 0, PICKUP),
            Check(self::Check::TableResult),
            Click(0, 0, QUICK_MOVE),
            Check(self::Check::TableShiftCraft),
            Close,
            InventoryWindow,
            // Window 0: 0 the result, 1..=4 the grid, 9..=35 the inventory, 36..=44 the hotbar.
            Click(40, 0, PICKUP),
            Check(self::Check::InvCursor),
            Click(1, 0, PICKUP),
            Check(self::Check::InvResult),
            Click(0, 0, QUICK_MOVE),
            Check(self::Check::InvShiftCraft),
            Report,
        ]);
        Self {
            survival,
            steps,
            next: 0,
            wait: 0,
            window: 0,
            at: None,
            checks: Vec::new(),
            done: false,
        }
    }

    fn check(&mut self, name: &str, ok: bool, detail: String) {
        if !ok {
            eprintln!("clicks: FAILED {name}: {detail}");
        }
        self.checks
            .push(json!({ "check": name, "ok": ok, "saw": detail }));
    }

    /// One tick at cruising height, holding its chunk: the packets to send.
    pub fn tick(&mut self, pos: [f64; 3], sequence: &mut i32, seen: &Seen) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if self.done {
            return out;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return out;
        }
        let block = *self.at.get_or_insert(pos.map(|v| v.floor() as i32));
        let chest = [block[0] + 2, block[1] - 1, block[2]];
        let table = [block[0] - 2, block[1] - 1, block[2]];
        let Some(&step) = self.steps.get(self.next) else {
            return out;
        };
        let view = super::lock(&seen.0).clone();
        let slots = |w: i32| {
            view.windows
                .get(&w)
                .map(|(_, s)| s.clone())
                .unwrap_or_default()
        };
        let count_of = |w: i32, range: std::ops::RangeInclusive<usize>, item: i32| -> i32 {
            slots(w)
                .get(range)
                .unwrap_or(&[])
                .iter()
                .flatten()
                .filter(|(i, _)| *i == item)
                .map(|(_, c)| c)
                .sum()
        };
        let slot = |w: i32, i: usize| slots(w).get(i).copied().flatten();
        let mut advance = true;
        match step {
            Step::Clear => {
                out.push(
                    Serverbound::ChatCommand(play::ChatCommand {
                        command: "clear".into(),
                    })
                    .encode(),
                );
                self.wait = 10;
            }
            Step::Setup => {
                for (slot, item, count) in [
                    (36, CHEST, 1),
                    (37, CRAFTING_TABLE, 1),
                    (38, STONE, 8),
                    (39, DIRT, 10),
                    (40, OAK_LOG, 2),
                    (41, OAK_LOG, 3),
                    (42, COBBLESTONE, 64),
                ] {
                    out.push(
                        Serverbound::SetCreativeModeSlot(play::SetCreativeModeSlot {
                            slot,
                            item: Some(Stack::new(item, count)),
                        })
                        .encode(),
                    );
                }
                let select =
                    |slot| Serverbound::SetCarriedItem(play::SetCarriedItem { slot }).encode();
                out.push(select(0));
                out.push(use_on(chest, sequence));
                out.push(select(1));
                out.push(use_on(table, sequence));
                out.push(select(8));
                self.wait = 20;
            }
            Step::Survival => {
                out.push(
                    Serverbound::ChatCommand(play::ChatCommand {
                        command: "gamemode survival".into(),
                    })
                    .encode(),
                );
                self.wait = 20;
            }
            Step::OpenChest | Step::OpenTable => {
                if let Some(w) = super::lock(&seen.0).opened.take() {
                    self.window = w;
                    self.wait = 5;
                } else {
                    if self.wait == 0 {
                        out.push(use_on(
                            if matches!(step, Step::OpenChest) {
                                chest
                            } else {
                                table
                            },
                            sequence,
                        ));
                    }
                    // Wait for OpenScreen; ask again every 20 ticks.
                    self.wait = 20;
                    advance = false;
                }
            }
            Step::InventoryWindow => self.window = 0,
            Step::Click(slot, button, input) => {
                // The click claims an empty cursor: the server answers only if that is wrong.
                super::lock(&seen.0).cursor = None;
                let state = view.windows.get(&self.window).map_or(0, |(s, _)| *s);
                out.push(
                    Serverbound::ContainerClick(play::ContainerClick {
                        container: self.window,
                        state,
                        slot,
                        button,
                        input,
                        changed: Vec::new(),
                        carried: None,
                    })
                    .encode(),
                );
                self.wait = 3;
            }
            Step::StackBack => {
                super::lock(&seen.0).cursor = None;
                let at = (0..27)
                    .find(|&i| slot(self.window, i).is_some_and(|(item, _)| item == COBBLESTONE));
                let state = view.windows.get(&self.window).map_or(0, |(s, _)| *s);
                out.push(
                    Serverbound::ContainerClick(play::ContainerClick {
                        container: self.window,
                        state,
                        slot: at.map_or(0, |i| i as i16),
                        button: 0,
                        input: QUICK_MOVE,
                        changed: Vec::new(),
                        carried: None,
                    })
                    .encode(),
                );
                self.wait = 3;
            }
            Step::Close => {
                out.push(
                    Serverbound::ContainerClose(play::ContainerClose {
                        container: self.window,
                    })
                    .encode(),
                );
                self.wait = 5;
            }
            Step::Check(c) => {
                let w = self.window;
                let cursor = view.cursor;
                match c {
                    Check::Drag => {
                        let got: Vec<_> = (0..4).map(|i| slot(w, i)).collect();
                        let want = vec![Some((STONE, 2)), Some((STONE, 2)), Some((STONE, 2)), None];
                        self.check(
                            "chest drag: 8 stone over slots 0-2",
                            got == want && cursor == Some((STONE, 2)),
                            format!("slots 0-3 {got:?}, cursor {cursor:?}"),
                        );
                    }
                    Check::StoneBack => self.check(
                        "cursor put back in the hotbar",
                        cursor.is_none() && slot(w, 56) == Some((STONE, 2)),
                        format!("cursor {cursor:?}, slot 56 {:?}", slot(w, 56)),
                    ),
                    Check::DirtIn => self.check(
                        "shift-click dirt into the chest",
                        slot(w, 3) == Some((DIRT, 10)) && slot(w, 57).is_none(),
                        format!(
                            "chest slot 3 {:?}, hotbar slot 57 {:?}",
                            slot(w, 3),
                            slot(w, 57)
                        ),
                    ),
                    Check::DirtOut => self.check(
                        "shift-click dirt out of the chest",
                        slot(w, 3).is_none() && count_of(w, 27..=62, DIRT) == 10,
                        format!(
                            "chest slot 3 {:?}, dirt in the inventory {}",
                            slot(w, 3),
                            count_of(w, 27..=62, DIRT)
                        ),
                    ),
                    Check::StackIn => self.check(
                        "shift-click 64 cobblestone into the chest",
                        count_of(w, 0..=26, COBBLESTONE) == 64 && slot(w, 60).is_none(),
                        format!(
                            "cobblestone in the chest {}, hotbar slot 60 {:?}",
                            count_of(w, 0..=26, COBBLESTONE),
                            slot(w, 60)
                        ),
                    ),
                    Check::StackOut => self.check(
                        "shift-click 64 cobblestone out of the chest",
                        count_of(w, 0..=26, COBBLESTONE) == 0
                            && count_of(w, 27..=62, COBBLESTONE) == 64,
                        format!(
                            "cobblestone in the chest {}, in the inventory {}",
                            count_of(w, 0..=26, COBBLESTONE),
                            count_of(w, 27..=62, COBBLESTONE)
                        ),
                    ),
                    Check::TableCursor | Check::InvCursor => {
                        let want = if matches!(c, Check::TableCursor) {
                            3
                        } else {
                            2
                        };
                        self.check(
                            if matches!(c, Check::TableCursor) {
                                "table: logs picked up"
                            } else {
                                "2x2: logs picked up"
                            },
                            cursor == Some((OAK_LOG, want)),
                            format!("cursor {cursor:?}"),
                        );
                    }
                    Check::TableResult | Check::InvResult => {
                        let logs = if matches!(c, Check::TableResult) {
                            3
                        } else {
                            2
                        };
                        self.check(
                            if matches!(c, Check::TableResult) {
                                "table: logs in the grid, 4 planks shown"
                            } else {
                                "2x2: logs in the grid, 4 planks shown"
                            },
                            slot(w, 1) == Some((OAK_LOG, logs))
                                && slot(w, 0) == Some((OAK_PLANKS, 4))
                                && cursor.is_none(),
                            format!(
                                "result {:?}, grid slot 1 {:?}, cursor {cursor:?}",
                                slot(w, 0),
                                slot(w, 1)
                            ),
                        );
                    }
                    Check::TableShiftCraft => self.check(
                        "table: shift-craft 3 logs into 12 planks",
                        count_of(w, 10..=45, OAK_PLANKS) == 12
                            && slot(w, 1).is_none()
                            && slot(w, 0).is_none(),
                        format!(
                            "planks in the inventory {}, result {:?}, grid slot 1 {:?}",
                            count_of(w, 10..=45, OAK_PLANKS),
                            slot(w, 0),
                            slot(w, 1)
                        ),
                    ),
                    Check::InvShiftCraft => self.check(
                        "2x2: shift-craft 2 logs into 8 more planks",
                        count_of(0, 9..=44, OAK_PLANKS) == 20
                            && slot(0, 1).is_none()
                            && slot(0, 0).is_none(),
                        format!(
                            "planks in the inventory {}, result {:?}, grid slot 1 {:?}",
                            count_of(0, 9..=44, OAK_PLANKS),
                            slot(0, 0),
                            slot(0, 1)
                        ),
                    ),
                }
            }
            Step::Report => {
                let failed = self.checks.iter().filter(|c| c["ok"] == false).count();
                println!(
                    "{}",
                    json!({ "clicks": {
                        "mode": if self.survival { "survival" } else { "creative" },
                        "failed": failed,
                        "checks": self.checks,
                        "closed_by_server": view.closed,
                    }})
                );
                self.done = true;
            }
        }
        if advance {
            self.next += 1;
        }
        out
    }
}

/// Right-click the top of `pos` with the main hand: on air, the held block goes there; on a chest or a table,
/// it opens.
fn use_on(pos: [i32; 3], sequence: &mut i32) -> Vec<u8> {
    *sequence += 1;
    Serverbound::UseItemOn(play::UseItemOn {
        hand: 0,
        pos,
        face: 1,
        cursor: [0.5, 1.0, 0.5],
        inside: false,
        world_border: false,
        sequence: *sequence,
    })
    .encode()
}
