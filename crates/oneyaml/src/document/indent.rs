//! The indentation an edit writes, counted against the alias byte budget.
//!
//! Every line of block text is indented as far as the place it is written
//! at, so a short value can write many times its size. The renderer counts
//! those spaces before it builds the text, and refuses them past
//! `Limits::alias_byte_budget`. One edit has the whole budget; the steps of
//! a patch share it with the text the patch copies. Where the documents of a
//! stream share the budget, either has what the others left of it.

use std::sync::atomic::{AtomicUsize, Ordering};

use oneyaml_core::Span;

use super::EditError;
use crate::construct::budget::indentation_budget_exceeded;

/// What one rendering may write.
#[derive(Clone, Copy)]
pub(super) struct Allowance {
    /// The budget in force, as the refusal names it.
    pub(super) budget: usize,
    /// How much of it is left.
    pub(super) room: usize,
    /// The bytes of the document the budget is for.
    pub(super) input: usize,
    /// Whether what is written must be known, not only that it fits.
    pub(super) summed: bool,
    /// Whether the budget is the one a stream's documents share.
    pub(super) shared: bool,
}

impl Allowance {
    pub(super) const UNBOUNDED: Self = Self {
        budget: usize::MAX,
        room: usize::MAX,
        input: 0,
        summed: false,
        shared: false,
    };
}

/// The state of a patch's budget on its document: the budget, what is left of
/// it, and whether a stream's documents share it.
#[derive(Default)]
pub(super) struct Meter {
    /// The budget of the running patch and what is left of it.
    pub(super) patch: Option<(usize, usize, bool)>,
    /// What the latest rendering wrote. (Atomic only so
    /// that a shared document stays `Sync`.)
    written: AtomicUsize,
}

impl Meter {
    pub(super) fn note(&self, bytes: usize) {
        self.written.store(bytes, Ordering::Relaxed);
    }

    pub(super) fn pending(&self) -> usize {
        self.written.load(Ordering::Relaxed)
    }

    pub(super) fn take(&mut self) -> usize {
        std::mem::take(self.written.get_mut())
    }
}

/// The spaces at the start of the non-empty lines of `text` after its first,
/// each line's `n` spaces becoming `moved(n)`.
pub(super) fn indentation(text: &str, moved: impl Fn(usize) -> usize) -> usize {
    text.split(['\n', '\r'])
        .skip(1)
        .filter(|l| !l.is_empty())
        .map(|l| moved(l.len().saturating_sub(l.trim_start_matches(' ').len())))
        .fold(0, usize::saturating_add)
}

/// Whether `e` refuses indentation over the budget. No other way of writing
/// the value is tried after it: a smaller budget never changes what is
/// written, only whether it is.
pub(super) fn over_budget(e: &EditError) -> bool {
    matches!(e, EditError::Rejected { diagnostic }
        if diagnostic.code == oneyaml_core::code::ALIAS_BYTE_BUDGET_EXCEEDED)
}

/// The refusal of indentation past the budget, at `at`.
pub(super) fn refuse(a: Allowance, at: Span) -> EditError {
    EditError::rejected(&indentation_budget_exceeded(
        a.budget, a.input, at, a.shared,
    ))
}
