//! easy-horizon (Async): the block state index on an Async helper thread.
//!
//! The index is immutable once prepared, so the server thread lends its own `Arc` to the helpers
//! for one part of a mob pass ([`lend`]): a turn there converts states and reaches the generated
//! part dispatch as the server thread would. Which parts listen to a block lives in the game
//! thread's own parts table, which no other thread may read, so a helper asks the server thread
//! (`horizon_threads::relay`), once per hook and block for the part ([`key_listens`]).
use super::{INDEX, Index};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

thread_local! {
    /// The answers this helper got from the server thread during the part it runs now.
    static KEYS: RefCell<HashMap<(usize, mod_api::BlockKey), bool>> = RefCell::new(HashMap::new());
}

/// `f` with `index` as this thread's block state index, and the thread's own put back after, a
/// panic included. The answers [`key_listens`] keeps are for this lend only.
pub fn lend<R>(index: Option<Arc<Index>>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<Index>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let own = self.0.take();
            INDEX.with_borrow_mut(|index| *index = own);
            KEYS.with_borrow_mut(HashMap::clear);
        }
    }
    KEYS.with_borrow_mut(HashMap::clear);
    let own = INDEX.with_borrow_mut(|slot| std::mem::replace(slot, index));
    let _restore = Restore(own);
    f()
}

/// `block_key_listens`, answered by the server thread when this thread runs Async helper work.
pub(super) fn key_listens(hook: mod_api::HookId, key: mod_api::BlockKey) -> bool {
    if !horizon_threads::relay::on_helper() {
        return mod_api::__private::block_key_listens(hook, key);
    }
    if let Some(known) = KEYS.with_borrow(|keys| keys.get(&(hook as usize, key)).copied()) {
        return known;
    }
    let listens = horizon_threads::relay::call_on_owner(|| {
        mod_api::__private::block_key_listens(hook, key)
    });
    KEYS.with_borrow_mut(|keys| keys.insert((hook as usize, key), listens));
    listens
}

/// `explosion_resistance_key_pure`, answered by the server thread on an Async helper.
pub(super) fn key_pure(key: mod_api::BlockKey) -> bool {
    if !horizon_threads::relay::on_helper() {
        return mod_api::__private::explosion_resistance_key_pure(key);
    }
    horizon_threads::relay::call_on_owner(|| mod_api::__private::explosion_resistance_key_pure(key))
}
