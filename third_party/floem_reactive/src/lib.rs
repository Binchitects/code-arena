//! # Floem Reactive
//!
//! [`RwSignal::new_split`](RwSignal::new_split) returns a separated [`ReadSignal`] and [`WriteSignal`] for a variable.
//! An existing `RwSignal` may be converted using [`RwSignal::read_only`](RwSignal::read_only)
//! and [`RwSignal::write_only`](RwSignal::write_only) where necessary, but the reverse is not possible.

mod base;
mod context;
mod effect;
mod get_update_fn;
mod id;
mod impls;
mod memo;
mod read;
mod runtime;
mod scope;
mod signal;
mod trigger;
mod write;

pub use base::{create_base_signal, BaseSignal};
pub use context::{provide_context, use_context};
pub use effect::{batch, create_effect, create_stateful_updater, create_updater, untrack};
pub use get_update_fn::{create_get_update, GetUpdateFn};
pub use memo::{create_memo, Memo};
pub use read::{ReadSignalValue, SignalGet, SignalRead, SignalTrack, SignalWith};
pub use scope::{as_child_of_current_scope, with_scope, Scope};
pub use signal::{create_rw_signal, create_signal, ReadSignal, RwSignal, WriteSignal};
pub use trigger::{create_trigger, Trigger};
pub use write::{SignalUpdate, SignalWrite, WriteSignalValue};

/// Code Arena: what the reactive runtime of this thread holds now (CODE_ARENA_MEMDIAG): the signals, memos and
/// triggers alive, the scopes that have children, the children (signals, effects and scopes) they hold, the
/// contexts, the effects waiting, and how many ids were ever made.
pub fn memdiag_stats() -> (usize, usize, usize, usize, usize, u64) {
    runtime::RUNTIME.with(|r| {
        let children = r.children.borrow();
        (
            r.signals.borrow().len(),
            children.len(),
            children.values().map(|c| c.len()).sum(),
            r.contexts.borrow().len(),
            r.pending_effects.borrow().len(),
            id::made(),
        )
    })
}
