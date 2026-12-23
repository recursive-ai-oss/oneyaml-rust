//! What `%TAG` prefixes add to the tags of an event stream, counted against
//! `Limits::alias_byte_budget`.

use std::borrow::Borrow;
use std::collections::BTreeMap;

use oneyaml_core::{Diagnostic, Label, Limits, Settings, Span, code};

use super::{Event, EventKind, Sourced, TagKey};

/// The expanded-size budget of an event stream.
///
/// A tag written with a `%TAG` handle stands for its directive's prefix and
/// its own suffix. A consumer that writes tags out passes every event to
/// [`ExpansionBudget::event`], in order, and stops when it is refused, so
/// that written-out tags count against [`Limits::alias_byte_budget`] as they
/// do in the typed reads of `oneyaml`. The parser does not apply this count
/// by itself.
///
/// Under limits derived from [`Limits::untrusted()`]
/// ([`Limits::get_alias_budgets_per_stream`]) the documents of a stream share
/// the budget: it counts over them all, against the bytes of the stream read
/// so far, so make one `ExpansionBudget` for each stream. Under the others
/// the count starts again with each document, and a consumer that keeps
/// every document of a stream sets its own limit for the whole.
///
/// The count is the one the typed reads of `oneyaml` make, with the same
/// code (`Y2009`): each node tag written with a `%TAG` handle costs its
/// directive's decoded prefix, against the budget for the bytes read so
/// far. A consumer that also copies anchored
/// nodes for their aliases adds those copies with
/// [`ExpansionBudget::charge`].
///
/// ```
/// use oneyaml_syntax::event::ExpansionBudget;
/// use oneyaml_syntax::events_with;
/// use oneyaml_core::{Limits, Settings};
///
/// let yaml = "%TAG !e! tag:example.com,2000:\n---\n[!e!a 1, !e!b 2]\n";
/// let settings = Settings::new().limits(Limits::new().alias_byte_budget(30));
/// let mut budget = ExpansionBudget::new(&settings);
/// let refusal = events_with(yaml, &settings).find_map(|e| budget.event(&e).err());
/// assert_eq!(refusal.unwrap().code.get(), 2009);
/// ```
#[derive(Clone, Debug)]
pub struct ExpansionBudget<'a> {
    limits: Limits,
    /// Bytes charged in the current document, or in the stream where its
    /// documents share the budget.
    spent: usize,
    /// Where the current document (or the stream) starts, and its bytes
    /// read so far.
    start: usize,
    read: usize,
    /// Decoded length of each directive's prefix, decoded once.
    prefixes: BTreeMap<TagKey<'a>, usize>,
}

impl<'a> ExpansionBudget<'a> {
    /// A budget under `settings`' limits, for the events of one stream.
    #[must_use]
    pub fn new(settings: &Settings) -> Self {
        Self {
            limits: settings.get_limits().clone(),
            spent: 0,
            start: 0,
            read: 0,
            prefixes: BTreeMap::new(),
        }
    }

    /// Counts the next event of the stream.
    ///
    /// # Errors
    ///
    /// `Y2009` at the event when its tag takes the count past the
    /// budget. Nothing is charged for it.
    pub fn event<E: Borrow<Event<'a>>>(
        &mut self,
        event: &Sourced<'a, E>,
    ) -> Result<(), Box<Diagnostic>> {
        let span = event.event().span();
        match event.event().kind() {
            EventKind::StreamStart => {
                self.spent = 0;
                self.start = 0;
                self.read = 0;
            }
            EventKind::DocumentStart { .. } if self.limits.get_alias_budgets_per_stream() => {
                self.read_to(span.end);
            }
            EventKind::DocumentStart { .. } => {
                self.spent = 0;
                self.start = span.start;
                self.read = span.len();
            }
            EventKind::DocumentEnd { .. }
            | EventKind::MappingEnd
            | EventKind::SequenceEnd
            | EventKind::Alias => self.read_to(span.end),
            EventKind::MappingStart { .. }
            | EventKind::SequenceStart { .. }
            | EventKind::Scalar { .. } => {
                self.read_to(span.end);
                let Some(tag) = event.tag_source() else {
                    return Ok(());
                };
                let Some(key) = tag.prefix_key() else {
                    return Ok(());
                };
                let len = *self.prefixes.entry(key).or_insert_with(|| {
                    let bytes = tag.directive_prefix().unwrap_or_default();
                    // Whole characters: the bytes of one the suffix
                    // completes are the tag's own.
                    match core::str::from_utf8(&bytes) {
                        Ok(_) => bytes.len(),
                        Err(e) => e.valid_up_to(),
                    }
                });
                self.charge(len, span)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Counts `bytes` the consumer is about to copy at `span`, in the
    /// current document (against the budget the event's tag would be).
    ///
    /// For an alias, that is the most text the consumer can hand out for
    /// the anchored node and the nodes below it: of each, its value, its
    /// anchor name, and its tag, written out or as written with its
    /// handle, whichever is longer.
    ///
    /// # Errors
    ///
    /// `Y2009` at `span` when they do not fit. Nothing is charged.
    pub fn charge(&mut self, bytes: usize, span: Span) -> Result<(), Box<Diagnostic>> {
        let spent = self.spent.saturating_add(bytes);
        if let Some(budget) = self.limits.get_alias_byte_budget(self.read) {
            if bytes > 0 && spent > budget {
                return Err(Box::new(self.exceeded(budget, span)));
            }
        }
        self.spent = spent;
        Ok(())
    }

    fn read_to(&mut self, end: usize) {
        self.read = self.read.max(end.saturating_sub(self.start));
    }

    /// The refusal, worded as the typed reads word it.
    fn exceeded(&self, budget: usize, span: Span) -> Diagnostic {
        let read = self.read;
        let (what, scope) = if self.limits.get_alias_budgets_per_stream() {
            ("stream", "for all documents of the stream together")
        } else {
            ("document", "for this document")
        };
        Diagnostic::error(
            code::ALIAS_BYTE_BUDGET_EXCEEDED,
            format!(
                "expansion (alias copies and `%TAG` prefixes repeated per use) \
                 materialises more than {budget} bytes \
                 (after {read} bytes of the {what})"
            ),
            Label::new(span, ""),
        )
        .with_help(format!(
            "raise Limits::alias_byte_budget (currently {budget} {scope}), \
             or use Limits::unlimited() for fully trusted input"
        ))
    }
}
