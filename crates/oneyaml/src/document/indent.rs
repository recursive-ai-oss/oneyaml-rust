//! The indentation an edit writes, counted against the alias byte budget.
//!
//! Every line of block text is indented as far as the place it is written
//! at, so a short value can write many times its size. The renderer counts
//! those spaces before it builds the text, and refuses them past
//! `Limits::alias_byte_budget`. Lines already in the document that an edit
//! writes again count the spaces they gain, and blank lines copied to a new
//! entry count their line breaks. One edit has the whole budget; the steps
//! of a patch share it with the text the patch copies.

use std::sync::atomic::{AtomicUsize, Ordering};

use oneyaml_core::Span;

use super::EditError;
use super::carry::split_keep;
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
}

impl Allowance {
    pub(super) const UNBOUNDED: Self = Self {
        budget: usize::MAX,
        room: usize::MAX,
        input: 0,
        summed: false,
    };
}

/// The state of a patch's budget on its document.
#[derive(Default)]
pub(super) struct Meter {
    /// The budget of the running patch and what is left of it.
    pub(super) patch: Option<(usize, usize)>,
    /// What the latest rendering wrote, or [`UNCOUNTED`]. (Atomic only so
    /// that a shared document stays `Sync`.)
    written: AtomicUsize,
    /// What the earlier steps of the running patch or move wrote besides
    /// their renderings: lines already there, written again further in.
    done: usize,
}

/// No rendering has counted what it wrote.
const UNCOUNTED: usize = usize::MAX;

impl Meter {
    pub(super) fn note(&self, bytes: usize) {
        self.written.store(bytes, Ordering::Relaxed);
    }

    /// What was noted since the last [`Meter::reset`].
    pub(super) fn noted(&self) -> Option<usize> {
        Some(self.written.load(Ordering::Relaxed)).filter(|&n| n != UNCOUNTED)
    }

    /// Forgets what the latest rendering wrote, before an attempt.
    pub(super) fn reset(&self) {
        self.note(UNCOUNTED);
    }

    /// Keeps `bytes` that a step of a patch or a move wrote.
    pub(super) fn keep(&mut self, bytes: usize) {
        if self.patch.is_some() {
            self.done = self.done.saturating_add(bytes);
        }
    }

    /// What is left of the budget of the running patch.
    pub(super) fn left(&self) -> Option<(usize, usize)> {
        self.patch
            .map(|(budget, room)| (budget, room.saturating_sub(self.done)))
    }

    pub(super) fn take(&mut self) -> usize {
        let written = self.noted().unwrap_or(0);
        *self.written.get_mut() = 0;
        std::mem::take(&mut self.done).saturating_add(written)
    }
}

/// The spaces at the start of the non-empty lines of `text` after its first,
/// each line's `n` spaces becoming `moved(n)`.
pub(super) fn indentation(text: &str, moved: impl Fn(usize) -> usize) -> usize {
    text.as_bytes()
        .split(|&b| b == b'\n' || b == b'\r')
        .skip(1)
        .filter(|l| !l.is_empty())
        .map(|l| moved(l.iter().take_while(|&&b| b == b' ').count()))
        .fold(0, usize::saturating_add)
}

/// Lines of `text` written with their comment lines at column `col`: the
/// spaces those lines gain, and the length of the result.
pub(super) fn comments_measure(text: &str, col: usize) -> (usize, usize) {
    let (mut gained, mut len) = (0usize, 0usize);
    for l in split_keep(text) {
        let t = l.trim_start_matches([' ', '\t']);
        if t.starts_with('#') {
            gained = gained.saturating_add(col.saturating_sub(l.len().saturating_sub(t.len())));
            len = len.saturating_add(col).saturating_add(t.len());
        } else {
            len = len.saturating_add(l.len());
        }
    }
    (gained, len)
}

/// `text` with its comment lines written at column `col`.
pub(super) fn comments_at(text: &str, col: usize) -> String {
    let mut out = String::with_capacity(text.len());
    for l in split_keep(text) {
        let t = l.trim_start_matches([' ', '\t']);
        if t.starts_with('#') {
            out.extend(std::iter::repeat_n(' ', col));
            out.push_str(t);
        } else {
            out.push_str(l);
        }
    }
    out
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
    EditError::rejected(&indentation_budget_exceeded(a.budget, a.input, at))
}
