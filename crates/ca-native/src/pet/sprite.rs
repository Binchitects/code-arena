//! The character on the PET's card, beside its jobs: none is drawn yet, and the card is as it was before there was one.

use floem::reactive::Memo;
use floem::views::{Decorators, empty};
use floem::{AnyView, IntoView};

use crate::jobs::Job;
use crate::state::Ui;

/// The character, over the quick task. `busy`: the jobs the card lists (while one waits on a question the character
/// is small, so that it never lies over the question).
pub(super) fn view(_ui: Ui, _busy: Memo<Vec<Job>>) -> AnyView {
    empty().style(|s| s.hide()).into_any()
}
