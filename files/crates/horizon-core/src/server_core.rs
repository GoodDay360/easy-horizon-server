//! ServerCore's optimizations (github.com/Wesley1808/ServerCore), built into the dedicated server
//! (easy-horizon). Off unless `server.toml`'s `[server_core_optimize]` turns them on
//! (`horizon_server_files::server_core`, the game's `server_core` module).
//!
//! This module holds the values that code in several crates reads while it runs: the merge radii
//! of dropped items and experience orbs, the orbs' merge fraction, the chunk-tick distance and
//! mob cap percentage that natural spawning reads, and whether a player may move into chunks that
//! are not loaded. The server thread writes them (at start, and when a dynamic setting changes
//! between ticks); everything reads vanilla's values until the dedicated server installs others.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Vanilla's `ItemEntity.mergeWithNeighbours` and `ExperienceOrb.scanForMerges` reach: 0.5 blocks.
pub const VANILLA_MERGE_RADIUS: f64 = 0.5;
/// Vanilla's `ExperienceOrb.canMerge` fraction: `(id - seed) % 40 == 0`.
pub const VANILLA_XP_MERGE_FRACTION: u32 = 40;
/// The chunk-tick distance at and above which it changes nothing: a chunk whose middle is within
/// vanilla's 128 blocks of a player (`playerIsCloseEnoughForSpawning`) is never more than 8 chunks
/// from the player's chunk on either axis.
pub const NO_LIMIT_CHUNK_TICK_DISTANCE: u32 = 8;

static ITEM_MERGE_RADIUS: AtomicU64 = AtomicU64::new(VANILLA_MERGE_RADIUS.to_bits());
static XP_MERGE_RADIUS: AtomicU64 = AtomicU64::new(VANILLA_MERGE_RADIUS.to_bits());
static XP_MERGE_FRACTION: AtomicU32 = AtomicU32::new(VANILLA_XP_MERGE_FRACTION);
/// ServerCore's `CHUNK_TICK_DISTANCE` dynamic setting (its default 10 limits nothing).
static CHUNK_TICK_DISTANCE: AtomicU32 = AtomicU32::new(10);
/// ServerCore's `MOBCAP_PERCENTAGE` dynamic setting.
static MOBCAP_PERCENTAGE: AtomicU32 = AtomicU32::new(100);
static PREVENT_MOVING: AtomicBool = AtomicBool::new(false);

/// How far sideways a dropped item reaches for others to merge with (vanilla 0.5).
pub fn item_merge_radius() -> f64 {
    f64::from_bits(ITEM_MERGE_RADIUS.load(Ordering::Relaxed))
}

/// How far an experience orb reaches for others to merge with, on every axis (vanilla 0.5).
pub fn xp_merge_radius() -> f64 {
    f64::from_bits(XP_MERGE_RADIUS.load(Ordering::Relaxed))
}

/// The `n` of `ExperienceOrb.canMerge`'s `(id - seed) % n == 0` (vanilla 40; 1 lets every pair).
pub fn xp_merge_fraction() -> u32 {
    XP_MERGE_FRACTION.load(Ordering::Relaxed).max(1)
}

/// Installs the merge settings. A negative or non-finite radius keeps vanilla's, as in ServerCore.
pub fn set_merging(item_radius: f64, xp_radius: f64, xp_fraction: u32) {
    let radius = |r: f64| {
        if r.is_finite() && r >= 0.0 {
            r
        } else {
            VANILLA_MERGE_RADIUS
        }
    };
    ITEM_MERGE_RADIUS.store(radius(item_radius).to_bits(), Ordering::Relaxed);
    XP_MERGE_RADIUS.store(radius(xp_radius).to_bits(), Ordering::Relaxed);
    XP_MERGE_FRACTION.store(xp_fraction.max(1), Ordering::Relaxed);
}

/// The chunk-tick distance in force: natural spawning only picks chunks this many chunks or fewer
/// from a player's chunk (ServerCore's `ChunkTickManager.isChunkTickable`).
pub fn chunk_tick_distance() -> u32 {
    CHUNK_TICK_DISTANCE.load(Ordering::Relaxed)
}

pub fn set_chunk_tick_distance(distance: u32) {
    CHUNK_TICK_DISTANCE.store(distance, Ordering::Relaxed);
}

/// Whether the chunk-tick distance is low enough to take any chunk away from natural spawning.
pub fn chunk_tick_distance_limits() -> bool {
    chunk_tick_distance() < NO_LIMIT_CHUNK_TICK_DISTANCE
}

/// Whether chunk `(cx, cz)` is within the chunk-tick distance of the player standing at
/// `(x, z)`: the chessboard distance between their chunks (`ChunkPos.getChessboardDistance`).
pub fn within_chunk_tick_distance(x: f64, z: f64, (cx, cz): (i32, i32)) -> bool {
    if !chunk_tick_distance_limits() {
        return true;
    }
    let (px, pz) = (
        i64::from((x.floor() as i32) >> 4),
        i64::from((z.floor() as i32) >> 4),
    );
    let d = (i64::from(cx) - px).abs().max((i64::from(cz) - pz).abs());
    d <= i64::from(chunk_tick_distance())
}

/// The mob cap percentage in force (100: vanilla's caps).
pub fn mobcap_percentage() -> u32 {
    MOBCAP_PERCENTAGE.load(Ordering::Relaxed)
}

pub fn set_mobcap_percentage(percentage: u32) {
    MOBCAP_PERCENTAGE.store(percentage, Ordering::Relaxed);
}

/// One category's cap under the percentage in force: ServerCore's `(int) (max * (percentage /
/// 100F))`, so 100 % gives the cap back unchanged.
pub fn scaled_mobcap(cap: u32) -> u32 {
    let percentage = mobcap_percentage();
    if percentage == 100 {
        return cap;
    }
    let modifier = f64::from(percentage as f32 / 100.0);
    (f64::from(cap) * modifier) as u32
}

/// Whether a player's move into chunks that are not loaded is refused.
pub fn prevent_moving_into_unloaded_chunks() -> bool {
    PREVENT_MOVING.load(Ordering::Relaxed)
}

pub fn set_prevent_moving_into_unloaded_chunks(on: bool) {
    PREVENT_MOVING.store(on, Ordering::Relaxed);
}

/// The chunks a move of the box `[min, max]` (x and z) by `(dx, dz)` needs loaded: the box grown
/// towards the move, then by 3 blocks on every side (Paper's `areChunksLoadedForMove`, which
/// ServerCore uses). `loaded(cx, cz)` answers for one chunk.
pub fn chunks_loaded_for_move(
    min: [f64; 2],
    max: [f64; 2],
    (dx, dz): (f64, f64),
    loaded: impl Fn(i32, i32) -> bool,
) -> bool {
    // `AABB.expandTowards(dx, 0, dz)`.
    let (min_x, max_x) = if dx < 0.0 {
        (min[0] + dx, max[0])
    } else {
        (min[0], max[0] + dx)
    };
    let (min_z, max_z) = if dz < 0.0 {
        (min[1] + dz, max[1])
    } else {
        (min[1], max[1] + dz)
    };
    if !(min_x.is_finite() && max_x.is_finite() && min_z.is_finite() && max_z.is_finite()) {
        return false;
    }
    let block = |v: f64| v.floor() as i64;
    let lo_x = (block(min_x - 1.0e-7) - 3) >> 4;
    let hi_x = (block(max_x + 1.0e-7) + 3) >> 4;
    let lo_z = (block(min_z - 1.0e-7) - 3) >> 4;
    let hi_z = (block(max_z + 1.0e-7) + 3) >> 4;
    // A move that would need more than a few chunks is refused by the movement checks first; a
    // huge one (a teleport-sized packet) is not looped over here.
    if hi_x - lo_x > 64 || hi_z - lo_z > 64 {
        return false;
    }
    for cx in lo_x..=hi_x {
        for cz in lo_z..=hi_z {
            let (Ok(cx), Ok(cz)) = (i32::try_from(cx), i32::try_from(cz)) else {
                return false;
            };
            if !loaded(cx, cz) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_needs_the_chunks_three_blocks_past_its_box() {
        // A player box at x 14.7..15.3 moving 0.5 east reaches x 15.8 + 3 = block 18: chunk 1.
        let loaded = |only: &'static [(i32, i32)]| move |cx: i32, cz: i32| only.contains(&(cx, cz));
        let box_min = [14.7, 4.7];
        let box_max = [15.3, 5.3];
        assert!(!chunks_loaded_for_move(
            box_min,
            box_max,
            (0.5, 0.0),
            loaded(&[(0, 0)])
        ));
        assert!(chunks_loaded_for_move(
            box_min,
            box_max,
            (0.5, 0.0),
            loaded(&[(0, 0), (1, 0), (0, -1), (1, -1)])
        ));
        // z 4.7 - 3 = block 1, so chunk -1 on z is not needed; it is on x the move goes.
        assert!(chunks_loaded_for_move(
            box_min,
            box_max,
            (0.5, 0.0),
            loaded(&[(0, 0), (1, 0)])
        ));
    }

    #[test]
    fn the_mobcap_percentage_truncates_as_servercore_does() {
        set_mobcap_percentage(100);
        assert_eq!(scaled_mobcap(70), 70);
        set_mobcap_percentage(50);
        assert_eq!(scaled_mobcap(70), 35);
        assert_eq!(scaled_mobcap(5), 2);
        set_mobcap_percentage(30);
        assert_eq!(scaled_mobcap(10), 3);
        set_mobcap_percentage(100);
    }

    #[test]
    fn the_chunk_tick_distance_is_chessboard_from_the_players_chunk() {
        set_chunk_tick_distance(2);
        // A player at block (-1, 33): chunk (-1, 2).
        assert!(within_chunk_tick_distance(-0.5, 33.0, (1, 4)));
        assert!(!within_chunk_tick_distance(-0.5, 33.0, (2, 2)));
        assert!(!within_chunk_tick_distance(-0.5, 33.0, (-1, -1)));
        set_chunk_tick_distance(10);
        assert!(within_chunk_tick_distance(-0.5, 33.0, (60, 60)));
    }
}
