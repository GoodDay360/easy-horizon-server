//! `[tt20]` (`server.toml`, easy-horizon): the tt20 mod's settings (github.com/snackbag/tt20),
//! built into the server instead of loaded as a mod. Read by both `horizon-server` (which checks
//! the file) and the dedicated game engine (which reads the section itself at start and on
//! `/tt20 reload`).
//!
//! The whole section is on by default (`enable = true`; `enable = false` turns it off; tt20's own
//! default is off). Every other key starts at tt20's own default (its `config.json` and `block_entity_mask.json`), under the same names with
//! `_` for `-`. Two keys of tt20's are not here: `time-acceleration`, which changes nothing on
//! Minecraft 26.x (vanilla's `ServerLevel.tickTime` writes the game time it worked out before
//! tt20's change), and `automatic-updater`, which asks tt20's site for updates.
//!
//! `vanilla_lagback` and `server_watchdog` count whether or not `enable` is on, as in tt20.

use horizon_core::tt20::Part;
use serde::{Deserialize, Serialize};

/// `[tt20]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tt20 {
    /// The whole feature (tt20's `enabled`). On by default (easy-horizon; tt20's own default is off).
    pub enable: bool,
    /// Experimental in tt20, off: ticking block entities tick again for each missed tick.
    pub block_entity_acceleration: bool,
    pub block_breaking_acceleration: bool,
    pub eating_acceleration: bool,
    pub potion_effect_acceleration: bool,
    pub fluid_acceleration: bool,
    pub pickup_acceleration: bool,
    pub portal_acceleration: bool,
    pub sleeping_acceleration: bool,
    pub bow_acceleration: bool,
    pub crossbow_acceleration: bool,
    pub random_tickspeed_acceleration: bool,
    pub mob_timer_acceleration: bool,
    pub warden_acceleration: bool,
    pub shrieker_acceleration: bool,
    /// Off in tt20: primed TNT burns its fuse faster.
    pub tnt_acceleration: bool,
    pub iframe_acceleration: bool,
    pub item_cooldown_acceleration: bool,
    /// `false`: a player's move that is too quick is dropped instead of sent back.
    pub vanilla_lagback: bool,
    /// `false`: the watchdog never stops a server whose tick hangs.
    pub server_watchdog: bool,
    /// How [`Self::block_entity_mask`] is read: `"whitelist"` (only the blocks named are sped up)
    /// or `"blacklist"` (all but those).
    pub block_entity_mask_type: String,
    /// Blocks whose block entities `block_entity_acceleration` speeds up: `namespace:path`, with
    /// `*` for a whole namespace or path (`"*:*"`, `"minecraft:*"`, `"*:furnace"`).
    pub block_entity_mask: Vec<String>,
}

impl Default for Tt20 {
    fn default() -> Self {
        Self {
            enable: true,
            block_entity_acceleration: false,
            block_breaking_acceleration: true,
            eating_acceleration: true,
            potion_effect_acceleration: true,
            fluid_acceleration: true,
            pickup_acceleration: true,
            portal_acceleration: true,
            sleeping_acceleration: true,
            bow_acceleration: true,
            crossbow_acceleration: true,
            random_tickspeed_acceleration: true,
            mob_timer_acceleration: true,
            warden_acceleration: true,
            shrieker_acceleration: true,
            tnt_acceleration: false,
            iframe_acceleration: true,
            item_cooldown_acceleration: true,
            vanilla_lagback: true,
            server_watchdog: true,
            block_entity_mask_type: "whitelist".to_owned(),
            block_entity_mask: vec!["*:*".to_owned()],
        }
    }
}

/// The acceleration keys, each with its [`Part`] bit and the label `/tt20 status` shows (tt20's
/// own wording).
pub const PARTS: [(&str, u32, &str); 17] = [
    ("block_entity_acceleration", Part::BlockEntity as u32, "Block entity acceleration"),
    ("block_breaking_acceleration", Part::BlockBreaking as u32, "Block breaking acceleration"),
    ("eating_acceleration", Part::Eating as u32, "Eating acceleration"),
    ("potion_effect_acceleration", Part::PotionEffect as u32, "Potion effect acceleration"),
    ("fluid_acceleration", Part::Fluid as u32, "Fluid acceleration"),
    ("pickup_acceleration", Part::Pickup as u32, "Pickup acceleration"),
    ("portal_acceleration", Part::Portal as u32, "Portal acceleration"),
    ("sleeping_acceleration", Part::Sleeping as u32, "Sleeping acceleration"),
    ("bow_acceleration", Part::Bow as u32, "Bow pull acceleration"),
    ("crossbow_acceleration", Part::Crossbow as u32, "Crossbow pull acceleration"),
    ("random_tickspeed_acceleration", Part::RandomTickSpeed as u32, "Random tickspeed acceleration"),
    ("mob_timer_acceleration", Part::MobTimer as u32, "Mob growth and breeding acceleration"),
    ("warden_acceleration", Part::Warden as u32, "Warden despawn acceleration"),
    ("shrieker_acceleration", Part::Shrieker as u32, "Sculk shrieker warning acceleration"),
    ("tnt_acceleration", Part::Tnt as u32, "TNT acceleration"),
    ("iframe_acceleration", Part::Iframe as u32, "Invulnerability frame acceleration"),
    ("item_cooldown_acceleration", Part::ItemCooldown as u32, "Item cooldown acceleration"),
];

impl Tt20 {
    /// Whether every key is still at its default, so a file without the section is written
    /// without it.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The section's own rules, with the key named in the error.
    pub fn check(&self) -> Result<(), String> {
        if !matches!(self.block_entity_mask_type.as_str(), "whitelist" | "blacklist") {
            return Err(format!(
                "tt20.block_entity_mask_type: \"{}\" is not \"whitelist\" or \"blacklist\"",
                self.block_entity_mask_type
            ));
        }
        for entry in &self.block_entity_mask {
            if !valid_mask_entry(entry) {
                return Err(format!(
                    "tt20.block_entity_mask: \"{entry}\" is not a block id (namespace:path, either part may be *)"
                ));
            }
        }
        Ok(())
    }

    /// A parsed `[tt20]` section, checked; the defaults when there was none. The callers parse
    /// `server.toml` themselves (this crate has no TOML parser of its own).
    pub fn checked(section: Option<Self>) -> Result<Self, String> {
        let settings = section.unwrap_or_default();
        settings.check().map_err(|e| format!("[tt20]: {e}"))?;
        Ok(settings)
    }

    /// The value of the acceleration key `key` (one of [`PARTS`]).
    pub fn part(&self, key: &str) -> bool {
        self.part_ref(key).is_some_and(|on| on)
    }

    /// Sets the acceleration key `key`; false when there is no such key.
    pub fn set_part(&mut self, key: &str, on: bool) -> bool {
        self.part_mut(key).map(|value| *value = on).is_some()
    }

    fn part_ref(&self, key: &str) -> Option<bool> {
        let mut copy = self.clone();
        copy.part_mut(key).map(|value| *value)
    }

    fn part_mut(&mut self, key: &str) -> Option<&mut bool> {
        Some(match key {
            "block_entity_acceleration" => &mut self.block_entity_acceleration,
            "block_breaking_acceleration" => &mut self.block_breaking_acceleration,
            "eating_acceleration" => &mut self.eating_acceleration,
            "potion_effect_acceleration" => &mut self.potion_effect_acceleration,
            "fluid_acceleration" => &mut self.fluid_acceleration,
            "pickup_acceleration" => &mut self.pickup_acceleration,
            "portal_acceleration" => &mut self.portal_acceleration,
            "sleeping_acceleration" => &mut self.sleeping_acceleration,
            "bow_acceleration" => &mut self.bow_acceleration,
            "crossbow_acceleration" => &mut self.crossbow_acceleration,
            "random_tickspeed_acceleration" => &mut self.random_tickspeed_acceleration,
            "mob_timer_acceleration" => &mut self.mob_timer_acceleration,
            "warden_acceleration" => &mut self.warden_acceleration,
            "shrieker_acceleration" => &mut self.shrieker_acceleration,
            "tnt_acceleration" => &mut self.tnt_acceleration,
            "iframe_acceleration" => &mut self.iframe_acceleration,
            "item_cooldown_acceleration" => &mut self.item_cooldown_acceleration,
            _ => return None,
        })
    }

    /// The parts on, as `horizon_core::tt20::Part` bits: none while `enable` is off.
    pub fn active_parts(&self) -> u32 {
        if !self.enable {
            return 0;
        }
        PARTS
            .iter()
            .filter(|(key, ..)| self.part(key))
            .fold(0, |bits, (_, bit, _)| bits | bit)
    }

    /// Whether block `id` (`namespace:path`) passes the block entity mask.
    pub fn mask_allows(&self, id: &str) -> bool {
        let named = self.block_entity_mask.iter().any(|entry| mask_matches(entry, id));
        if self.block_entity_mask_type == "blacklist" {
            !named
        } else {
            named
        }
    }
}

/// Whether `entry` is `namespace:path` with either part a `*`.
pub fn valid_mask_entry(entry: &str) -> bool {
    let mut parts = entry.split(':');
    let (Some(namespace), Some(path), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let ok = |part: &str, extra: &[u8]| {
        part == "*"
            || (!part.is_empty()
                && part
                    .bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.') || extra.contains(&b)))
    };
    ok(namespace, b"") && ok(path, b"/")
}

/// Whether mask `entry` names block `id`: tt20's `*:*`, `namespace:path`, `*:path` and
/// `namespace:*`.
pub fn mask_matches(entry: &str, id: &str) -> bool {
    let (Some((namespace, path)), Some((id_namespace, id_path))) =
        (entry.split_once(':'), id.split_once(':'))
    else {
        return false;
    };
    (namespace == "*" || namespace == id_namespace) && (path == "*" || path == id_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_section_is_on_with_tt20s_defaults() {
        let s = Tt20::default();
        assert!(s.enable);
        let parts = s.active_parts();
        assert_eq!(parts & (Part::BlockEntity as u32 | Part::Tnt as u32), 0);
        assert_ne!(parts & Part::Eating as u32, 0);
        let off = Tt20 {
            enable: false,
            ..Tt20::default()
        };
        assert_eq!(off.active_parts(), 0);
        assert!(!s.block_entity_acceleration && !s.tnt_acceleration);
        assert!(s.vanilla_lagback && s.server_watchdog);
        assert!(s.mask_allows("minecraft:furnace"));
        assert!(s.check().is_ok());
    }

    #[test]
    fn enabling_turns_on_tt20s_default_parts() {
        let s = Tt20 {
            enable: true,
            ..Tt20::default()
        };
        let parts = s.active_parts();
        // Everything but block entities (bit 0) and TNT (bit 14).
        assert_eq!(parts & 1, 0);
        assert_eq!(parts & (1 << 14), 0);
        assert_eq!(parts.count_ones(), 15);
    }

    #[test]
    fn every_key_turns_on_its_own_part() {
        let none = || {
            let mut s = Tt20 {
                enable: true,
                ..Tt20::default()
            };
            for (key, ..) in PARTS {
                assert!(s.set_part(key, false), "{key}");
            }
            s
        };
        assert_eq!(none().active_parts(), 0);
        for (key, bit, _) in PARTS {
            let mut s = none();
            s.set_part(key, true);
            assert!(s.part(key));
            assert_eq!(s.active_parts(), bit, "{key}");
        }
        assert!(!Tt20::default().set_part("time_acceleration", true));
    }

    #[test]
    fn the_mask_reads_tt20s_patterns() {
        let mut s = Tt20 {
            block_entity_mask: vec!["minecraft:*".into(), "*:hopper".into(), "mymod:oven".into()],
            ..Tt20::default()
        };
        assert!(s.mask_allows("minecraft:furnace"));
        assert!(s.mask_allows("othermod:hopper"));
        assert!(s.mask_allows("mymod:oven"));
        assert!(!s.mask_allows("mymod:press"));
        s.block_entity_mask_type = "blacklist".into();
        assert!(!s.mask_allows("minecraft:furnace"));
        assert!(s.mask_allows("mymod:press"));
    }

    #[test]
    fn bad_mask_entries_are_refused() {
        for bad in ["furnace", "a:b:c", ":furnace", "minecraft:", "Minecraft:furnace"] {
            let s = Tt20 {
                block_entity_mask: vec![bad.into()],
                ..Tt20::default()
            };
            assert!(s.check().is_err(), "{bad}");
        }
        let s = Tt20 {
            block_entity_mask_type: "greylist".into(),
            ..Tt20::default()
        };
        assert!(s.check().is_err());
    }
}
