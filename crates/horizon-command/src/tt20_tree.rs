//! `/tt20` on a dedicated server (easy-horizon's built-in tt20 mod), with tt20's own literals:
//! `/tt20`, `tps` and `status` for everyone, `toggle` for admins and `reload` for game masters.
//! The game runs the leaves (`game/runtime/tt20/commands.rs`).
use super::Dispatcher;

/// tt20's `toggle`: `LEVEL_ADMINS`.
const ADMINS: u8 = 3;
/// tt20's `reload`: `LEVEL_GAMEMASTERS`.
const GAMEMASTERS: u8 = 2;

pub fn register(d: &mut Dispatcher, root: usize) {
    let base = d.literal(root, "tt20");
    d.executes(base, "tt20.main");
    let tps = d.literal(base, "tps");
    d.executes(tps, "tt20.tps");
    let status = d.literal(base, "status");
    d.executes(status, "tt20.status");
    let toggle = d.literal(base, "toggle");
    d.requires(toggle, ADMINS);
    d.executes(toggle, "tt20.toggle");
    let reload = d.literal(base, "reload");
    d.requires(reload, GAMEMASTERS);
    d.executes(reload, "tt20.reload");
}

#[cfg(test)]
mod tests {
    use crate::{args::Registries, vanilla};

    #[test]
    fn tt20_has_tt20s_literals_and_permissions() {
        let d = vanilla::game_tree(false, false, true);
        let with = |permission: u8, line: &str| {
            let reg = Registries {
                permission,
                ..Registries::default()
            };
            d.parse(line, &reg).executable().ok().map(|e| e.1.to_owned())
        };
        assert_eq!(with(0, "tt20").as_deref(), Some("tt20.main"));
        assert_eq!(with(0, "tt20 tps").as_deref(), Some("tt20.tps"));
        assert_eq!(with(0, "tt20 status").as_deref(), Some("tt20.status"));
        assert_eq!(with(2, "tt20 toggle"), None);
        assert_eq!(with(3, "tt20 toggle").as_deref(), Some("tt20.toggle"));
        assert_eq!(with(1, "tt20 reload"), None);
        assert_eq!(with(2, "tt20 reload").as_deref(), Some("tt20.reload"));
        // Not on a server that isn't dedicated.
        assert!(vanilla::game_tree(false, false, false).find("tt20").is_none());
    }
}
