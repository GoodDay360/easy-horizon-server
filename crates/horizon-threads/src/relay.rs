//! easy-horizon (Async): run work on an owner thread while the helper that asked for it waits.
//!
//! The built-in Async mod ticks mobs in place on helper threads, but mod code only runs on the
//! server thread. When a helper's mob reaches a hook a mod listens to, the helper hands the call to
//! the owner (the server thread) with [`call_on_owner`] and blocks until the owner ran it; the owner
//! runs handed calls one at a time in [`Relay::serve`] while the helpers work, as the Java Async mod's
//! main thread pumps its tasks while it waits for its pool.
//!
//! Why it can't deadlock: the owner only ever waits for a request or for every helper to check out,
//! and it never holds anything a helper waits for while it runs a call; a helper only ever waits for
//! its own call. A helper checks out when its work ends, a panic included ([`Relay::helper`]), so
//! the owner never waits for a helper that is gone. [`Relay::new`] is told how many helpers will
//! check in, and the owner's [`Relay::serve`] returns once all of them checked out and no call is
//! left: a request can only come from a helper still checked in, which the owner is still serving.
//!
//! Panics: a call that panics on the owner is caught there and raised again on the helper that
//! asked, with the same payload; the owner goes on serving the others.
//!
//! The one unsafe step: the owner runs a closure that lives on the helper's stack and may borrow it.
//! That is sound for the same reason scoped threads are: the helper is blocked inside
//! [`Relay::call`] until the owner has finished with the closure and said so through the call's
//! slot, and the helper's frame outlives that. The slot itself is shared (`Arc`), not on the
//! helper's stack: the helper may wake and return while the owner is still inside the slot's unlock,
//! and the owner's reference keeps it alive until then (Miri found the stack version unsound). The contract on the closure (not checkable by the compiler,
//! as the borrows it carries are rarely `Send`): it must not carry anything tied to the helper's own
//! thread that the owner would use, such as a held lock guard. Mod hook dispatch, the intended
//! caller, borrows only its arguments and its host.
use std::any::Any;
use std::cell::Cell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;

/// A closure on a waiting helper's stack, its lifetime erased while the helper is blocked.
struct Erased(*mut (dyn FnMut() + 'static));
// SAFETY: only the owner dereferences it, while the helper that made it is blocked in `call` and
// does not touch the closure (see the module docs).
unsafe impl Send for Erased {}

/// Where the owner reports a call's end to the helper waiting on it; shared by the two.
struct Slot {
    state: Mutex<Option<Outcome>>,
    done: Condvar,
}

/// How a handed call ended: `None` normally, else its panic payload.
type Outcome = Option<Box<dyn Any + Send>>;

struct Request {
    call: Erased,
    slot: std::sync::Arc<Slot>,
}

struct State {
    queue: VecDeque<Request>,
    /// Helpers not yet checked out.
    helpers: usize,
}

/// One phase's relay: an owner thread and a known number of helpers (module docs).
pub struct Relay {
    owner: ThreadId,
    state: Mutex<State>,
    /// The owner waits on it for a request or for the last helper's check-out.
    wake: Condvar,
}

thread_local! {
    /// The relay of the helper work running on this thread, while it runs.
    static CURRENT: Cell<*const Relay> = const { Cell::new(std::ptr::null()) };
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Relay {
    /// A relay owned by this thread, for exactly `helpers` helpers, each of which must run its work
    /// through [`Self::helper`] (or the owner's [`Self::serve`] waits for it).
    pub fn new(helpers: usize) -> Self {
        Self {
            owner: std::thread::current().id(),
            state: Mutex::new(State {
                queue: VecDeque::new(),
                helpers,
            }),
            wake: Condvar::new(),
        }
    }

    /// Whether this is the owner's thread.
    pub fn is_owner(&self) -> bool {
        std::thread::current().id() == self.owner
    }

    /// One helper's `work`, on its own thread: [`call_on_owner`] reaches this relay while it runs,
    /// and the helper checks out when it ends, a panic included.
    pub fn helper<R>(&self, work: impl FnOnce() -> R) -> R {
        struct CheckOut<'a> {
            relay: &'a Relay,
            outer: *const Relay,
        }
        impl Drop for CheckOut<'_> {
            fn drop(&mut self) {
                CURRENT.with(|c| c.set(self.outer));
                let mut state = lock(&self.relay.state);
                state.helpers = state.helpers.saturating_sub(1);
                // Under the lock, so the owner sees the count only with the wake-up: this helper
                // touches nothing of the relay after the guard drops. (The relay outlives it anyway:
                // the helper borrows it until its work returns.)
                self.relay.wake.notify_all();
                drop(state);
            }
        }
        let outer = CURRENT.with(|c| c.replace(self as *const Relay));
        let _check_out = CheckOut { relay: self, outer };
        work()
    }

    /// `f` on the owner's thread, this thread waiting until it ran; on the owner, `f` here. Only from
    /// inside [`Self::helper`] (as [`call_on_owner`] does): a thread the owner doesn't count as a
    /// helper could ask after the owner stopped serving.
    pub fn call<R>(&self, f: impl FnOnce() -> R) -> R {
        if self.is_owner() {
            return f();
        }
        let mut f = Some(f);
        let mut out: Option<R> = None;
        let mut thunk = || {
            let f = f.take().expect("a handed call runs once");
            out = Some(f());
        };
        let thunk: &mut dyn FnMut() = &mut thunk;
        // SAFETY: lifetime erasure only; the owner calls it while this thread waits below, and this
        // frame (the closure, `f` and `out`) outlives the wait (module docs).
        let call = Erased(unsafe {
            std::mem::transmute::<*mut (dyn FnMut() + '_), *mut (dyn FnMut() + 'static)>(thunk)
        });
        let slot = std::sync::Arc::new(Slot {
            state: Mutex::new(None),
            done: Condvar::new(),
        });
        lock(&self.state).queue.push_back(Request {
            call,
            slot: std::sync::Arc::clone(&slot),
        });
        self.wake.notify_all();
        let mut outcome = lock(&slot.state);
        let ended = loop {
            if let Some(ended) = outcome.take() {
                break ended;
            }
            outcome = slot
                .done
                .wait(outcome)
                .unwrap_or_else(PoisonError::into_inner);
        };
        drop(outcome);
        if let Some(payload) = ended {
            resume_unwind(payload);
        }
        out.expect("a handed call that didn't panic set its result")
    }

    /// On the owner: runs the helpers' handed calls, one at a time, until every helper checked out
    /// and no call is left.
    pub fn serve(&self) {
        assert!(self.is_owner(), "only the relay's owner serves it");
        let mut state = lock(&self.state);
        loop {
            if let Some(request) = state.queue.pop_front() {
                drop(state);
                run(request);
                state = lock(&self.state);
                continue;
            }
            if state.helpers == 0 {
                return;
            }
            state = self.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// On the owner: runs the calls handed so far and returns, without waiting for more: what the
    /// owner does between its own pieces of work, so a helper waits at most one piece.
    pub fn serve_pending(&self) {
        assert!(self.is_owner(), "only the relay's owner serves it");
        loop {
            let Some(request) = lock(&self.state).queue.pop_front() else {
                return;
            };
            run(request);
        }
    }
}

/// Runs one handed call on the owner and tells its helper.
fn run(request: Request) {
    // SAFETY: the helper that made the request is blocked in `call` until the slot is written
    // below, so the closure is alive and nothing else touches it.
    let ended = catch_unwind(AssertUnwindSafe(|| unsafe { (*request.call.0)() })).err();
    // From here the helper may wake and return; this request's `Arc` keeps the slot alive until
    // the owner is done with it, its unlock included.
    let slot = request.slot;
    let mut outcome = lock(&slot.state);
    *outcome = Some(ended);
    slot.done.notify_one();
    drop(outcome);
    drop(slot);
}

/// `f` on the owner of the relay this thread's helper work runs for, waiting until it ran; with no
/// relay on this thread (the owner itself, or any thread outside a relay's helper work), `f` here.
pub fn call_on_owner<R>(f: impl FnOnce() -> R) -> R {
    let relay = CURRENT.with(Cell::get);
    if relay.is_null() {
        return f();
    }
    // SAFETY: `CURRENT` points at a relay only while that relay's `helper` runs on this thread,
    // which borrows it, so it is alive.
    unsafe { &*relay }.call(f)
}

/// Whether this thread runs a relay's helper work now (its mod calls go to the owner).
pub fn on_helper() -> bool {
    !CURRENT.with(Cell::get).is_null()
}

thread_local! {
    /// The value [`owner_scope`] lends this thread, with its type, while the scope runs.
    static OWNER_DATA: Cell<(*mut (), Option<std::any::TypeId>)> =
        const { Cell::new((std::ptr::null_mut(), None)) };
}

/// Lends `value` to this thread's [`with_owner_data`] calls while `f` runs: how the owner hands the
/// state only it holds (the level's attachments) to the calls it runs for its helpers. Only this
/// thread can reach it, and only inside `f`; an outer scope's value comes back after.
pub fn owner_scope<T: 'static, R>(value: &mut T, f: impl FnOnce() -> R) -> R {
    struct Restore((*mut (), Option<std::any::TypeId>));
    impl Drop for Restore {
        fn drop(&mut self) {
            OWNER_DATA.with(|c| c.set(self.0));
        }
    }
    let lent = (value as *mut T).cast::<()>();
    let outer = OWNER_DATA.with(|c| c.replace((lent, Some(std::any::TypeId::of::<T>()))));
    let _restore = Restore(outer);
    f()
}

/// `f` on the value an enclosing [`owner_scope`] on this thread lends, if it lends a `T`; `None`
/// otherwise (another thread, no scope, another type, or inside another `with_owner_data` of it,
/// which holds it for the while: no two mutable references at once).
pub fn with_owner_data<T: 'static, R>(f: impl FnOnce(&mut T) -> R) -> Option<R> {
    let (ptr, ty) = OWNER_DATA.with(Cell::get);
    if ptr.is_null() || ty != Some(std::any::TypeId::of::<T>()) {
        return None;
    }
    struct PutBack((*mut (), Option<std::any::TypeId>));
    impl Drop for PutBack {
        fn drop(&mut self) {
            OWNER_DATA.with(|c| c.set(self.0));
        }
    }
    // Taken out while `f` runs, so a nested call finds none.
    OWNER_DATA.with(|c| c.set((std::ptr::null_mut(), None)));
    let _put_back = PutBack((ptr, ty));
    // SAFETY: `ptr` is the `&mut T` an `owner_scope` on this thread holds for the whole of its `f`,
    // which this call runs inside (the slot is cleared when that scope ends); the type matched;
    // and the slot is empty while this reference lives, so it is the only one.
    Some(f(unsafe { &mut *ptr.cast::<T>() }))
}

/// A reference that may travel to helper threads but is only ever opened on the thread that made it:
/// what a helper hands back to its owner through [`call_on_owner`] (the game itself, which isn't
/// `Sync`). Opening it on another thread panics instead of racing, so no other thread can reach
/// `T` through it.
pub struct OwnerOnly<'a, T: ?Sized> {
    value: &'a T,
    owner: ThreadId,
}

// SAFETY: the reference is only dereferenced through `get`, which checks that it runs on the thread
// that made it; carrying or dropping the handle elsewhere touches nothing of `T`.
unsafe impl<T: ?Sized> Send for OwnerOnly<'_, T> {}
// SAFETY: as above: shared handles on other threads can't reach `T` either.
unsafe impl<T: ?Sized> Sync for OwnerOnly<'_, T> {}

impl<'a, T: ?Sized> OwnerOnly<'a, T> {
    /// `value`, owned by this thread.
    pub fn new(value: &'a T) -> Self {
        Self {
            value,
            owner: std::thread::current().id(),
        }
    }

    /// The value, on the thread that made the handle; panics on any other.
    pub fn get(&self) -> &'a T {
        assert!(
            std::thread::current().id() == self.owner,
            "an owner-only value was opened off its owner's thread"
        );
        self.value
    }
}

impl<T: ?Sized> Clone for OwnerOnly<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for OwnerOnly<'_, T> {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// Runs `scenario` on a thread of its own and fails if it doesn't end in time: a hang is a
    /// deadlock. Miri interprets the code, far slower: it gets longer and smaller runs.
    fn within_time(name: &str, scenario: impl FnOnce() + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let runner = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let r = catch_unwind(AssertUnwindSafe(scenario));
                let _ = tx.send(r.is_ok());
            })
            .unwrap();
        let limit = if cfg!(miri) { 3600 } else { 20 };
        match rx.recv_timeout(Duration::from_secs(limit)) {
            Ok(true) => {
                runner.join().unwrap();
            }
            Ok(false) => panic!("{name}: the scenario panicked"),
            Err(_) => panic!("{name}: deadlock (no end within {limit} s)"),
        }
    }

    #[test]
    fn a_call_on_the_owner_runs_inline() {
        within_time("inline", || {
            let relay = Relay::new(0);
            assert_eq!(relay.call(|| 7), 7);
            relay.serve();
            assert_eq!(call_on_owner(|| 8), 8, "no relay on this thread");
        });
    }

    #[test]
    fn helpers_calls_run_on_the_owner_and_return_their_results() {
        within_time("many", || {
            const HELPERS: usize = if cfg!(miri) { 3 } else { 8 };
            const CALLS: usize = if cfg!(miri) { 15 } else { 500 };
            let relay = Relay::new(HELPERS);
            let owner = std::thread::current().id();
            let ran = AtomicUsize::new(0);
            std::thread::scope(|s| {
                for h in 0..HELPERS {
                    let (relay, ran) = (&relay, &ran);
                    s.spawn(move || {
                        relay.helper(|| {
                            assert!(on_helper());
                            let mut local = Vec::new();
                            for i in 0..CALLS {
                                // Borrows this helper's stack, as a hook's arguments would.
                                let got = call_on_owner(|| {
                                    assert_eq!(std::thread::current().id(), owner);
                                    local.push(i);
                                    ran.fetch_add(1, Ordering::Relaxed);
                                    h * 10_000 + i
                                });
                                assert_eq!(got, h * 10_000 + i);
                            }
                            assert_eq!(local.len(), CALLS);
                        });
                        assert!(!on_helper(), "checked out");
                    });
                }
                relay.serve();
            });
            assert_eq!(ran.load(Ordering::Relaxed), HELPERS * CALLS);
        });
    }

    #[test]
    fn serve_returns_when_helpers_make_no_calls_or_finish_first() {
        within_time("quiet", || {
            let relay = Relay::new(3);
            std::thread::scope(|s| {
                for _ in 0..3 {
                    s.spawn(|| relay.helper(|| std::thread::sleep(Duration::from_millis(1))));
                }
                relay.serve();
            });
            // Helpers that end before the owner starts serving.
            let relay = Relay::new(2);
            std::thread::scope(|s| {
                let a = s.spawn(|| relay.helper(|| ()));
                let b = s.spawn(|| relay.helper(|| ()));
                a.join().unwrap();
                b.join().unwrap();
                relay.serve();
            });
        });
    }

    #[test]
    fn a_panicking_call_reaches_its_helper_and_the_owner_serves_on() {
        within_time("panic", || {
            let relay = Relay::new(2);
            let others = AtomicUsize::new(0);
            std::thread::scope(|s| {
                let bad = s.spawn(|| {
                    relay.helper(|| {
                        catch_unwind(AssertUnwindSafe(|| {
                            call_on_owner(|| panic!("from the hook"));
                        }))
                        .map_err(|p| p.downcast_ref::<&str>().copied())
                    })
                });
                s.spawn(|| {
                    relay.helper(|| {
                        for _ in 0..if cfg!(miri) { 10 } else { 100 } {
                            call_on_owner(|| others.fetch_add(1, Ordering::Relaxed));
                        }
                    })
                });
                relay.serve();
                assert_eq!(bad.join().unwrap(), Err(Some("from the hook")));
            });
            assert_eq!(
                others.load(Ordering::Relaxed),
                if cfg!(miri) { 10 } else { 100 }
            );
        });
    }

    #[test]
    fn a_helper_that_panics_outside_a_call_still_checks_out() {
        within_time("helper panic", || {
            let relay = Relay::new(2);
            std::thread::scope(|s| {
                let dying = s.spawn(|| relay.helper(|| panic!("helper work")));
                s.spawn(|| relay.helper(|| call_on_owner(|| ())));
                relay.serve();
                assert!(dying.join().is_err());
            });
        });
    }

    #[test]
    fn a_call_inside_a_handed_call_runs_inline_on_the_owner() {
        within_time("nested", || {
            let relay = Relay::new(1);
            std::thread::scope(|s| {
                s.spawn(|| {
                    relay.helper(|| {
                        let v = call_on_owner(|| call_on_owner(|| 5) + 1);
                        assert_eq!(v, 6);
                    })
                });
                relay.serve();
            });
        });
    }

    #[test]
    fn an_owner_only_value_opens_on_its_owner_and_nowhere_else() {
        within_time("owner only", || {
            // Not `Sync`: what the handle carries to helpers in place of the game.
            let value = std::cell::Cell::new(41);
            let handle = OwnerOnly::new(&value);
            let relay = Relay::new(1);
            std::thread::scope(|s| {
                s.spawn(|| {
                    relay.helper(|| {
                        assert!(
                            catch_unwind(AssertUnwindSafe(|| handle.get().get())).is_err(),
                            "opened on a helper"
                        );
                        // Through the relay it runs on the owner, where it opens.
                        call_on_owner(|| handle.get().set(handle.get().get() + 1));
                    })
                });
                relay.serve();
            });
            assert_eq!(value.get(), 42);
        });
    }

    #[test]
    fn the_owner_serves_between_its_own_pieces_of_work() {
        within_time("serve pending", || {
            const HELPERS: usize = if cfg!(miri) { 2 } else { 4 };
            let relay = Relay::new(HELPERS);
            let calls = AtomicUsize::new(0);
            std::thread::scope(|s| {
                for _ in 0..HELPERS {
                    s.spawn(|| {
                        relay.helper(|| {
                            for _ in 0..if cfg!(miri) { 5 } else { 50 } {
                                call_on_owner(|| calls.fetch_add(1, Ordering::Relaxed));
                            }
                        })
                    });
                }
                // The owner's own work, in pieces, serving between them; then the rest.
                for _ in 0..if cfg!(miri) { 5 } else { 50 } {
                    relay.serve_pending();
                    std::hint::black_box((0..1000).sum::<u64>());
                }
                relay.serve();
            });
            assert_eq!(
                calls.load(Ordering::Relaxed),
                HELPERS * if cfg!(miri) { 5 } else { 50 }
            );
        });
    }

    #[test]
    fn owner_data_is_lent_to_this_thread_only_and_once_at_a_time() {
        within_time("owner data", || {
            assert_eq!(with_owner_data::<u32, _>(|v| *v), None, "no scope");
            let mut value = 5u32;
            owner_scope(&mut value, || {
                assert_eq!(with_owner_data::<u64, _>(|v| *v), None, "another type");
                with_owner_data::<u32, _>(|v| {
                    *v += 1;
                    assert_eq!(with_owner_data::<u32, _>(|w| *w), None, "nested");
                });
                std::thread::scope(|s| {
                    s.spawn(|| assert_eq!(with_owner_data::<u32, _>(|v| *v), None, "other thread"));
                });
                // A helper's handed call runs on this thread, inside the scope: it reaches the value.
                let relay = Relay::new(1);
                std::thread::scope(|s| {
                    s.spawn(|| {
                        relay.helper(|| {
                            let got = call_on_owner(|| with_owner_data::<u32, _>(|v| {
                                *v += 10;
                                *v
                            }));
                            assert_eq!(got, Some(16));
                        })
                    });
                    relay.serve();
                });
                let mut inner = 100u32;
                owner_scope(&mut inner, || {
                    assert_eq!(with_owner_data::<u32, _>(|v| *v), Some(100), "inner scope");
                });
                assert_eq!(with_owner_data::<u32, _>(|v| *v), Some(16), "outer comes back");
            });
            assert_eq!(value, 16);
            assert_eq!(with_owner_data::<u32, _>(|v| *v), None, "scope over");
        });
    }

    #[test]
    fn many_short_phases_in_a_row_never_hang() {
        within_time("stress", || {
            for round in 0..if cfg!(miri) { 12 } else { 300 } {
                let helpers = 1 + round % 7;
                let relay = Relay::new(helpers);
                let sum = AtomicUsize::new(0);
                std::thread::scope(|s| {
                    for h in 0..helpers {
                        let (relay, sum) = (&relay, &sum);
                        s.spawn(move || {
                            relay.helper(|| {
                                for i in 0..(round % 5) {
                                    call_on_owner(|| sum.fetch_add(h + i, Ordering::Relaxed));
                                }
                            })
                        });
                    }
                    relay.serve();
                });
                let want: usize = (0..helpers)
                    .map(|h| (0..(round % 5)).map(|i| h + i).sum::<usize>())
                    .sum();
                assert_eq!(sum.load(Ordering::Relaxed), want, "round {round}");
            }
        });
    }
}
