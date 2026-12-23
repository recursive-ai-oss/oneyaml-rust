//! The alias budgets the documents of one parsed stream share
//! (`Limits::get_alias_budgets_per_stream`).
//!
//! Each document counts the largest amount any single read, patch or edit of
//! it has counted, and the stream's total is the sum of those, so reading a
//! document again adds nothing.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use oneyaml_core::Limits;

use crate::construct::budget::Used;

/// What the budgets grow with, fixed when the stream is parsed (so that
/// nothing a program writes raises them), and what has been counted.
#[derive(Debug)]
pub(super) struct StreamBudget {
    /// The nodes of the stream as parsed.
    pub(super) nodes: usize,
    /// Its bytes.
    pub(super) bytes: usize,
    ledger: Mutex<Ledger>,
}

impl StreamBudget {
    pub(super) fn new(nodes: usize, bytes: usize) -> Self {
        Self {
            nodes,
            bytes,
            ledger: Mutex::default(),
        }
    }

    /// The two budgets of the whole stream.
    pub(super) fn budget(&self, limits: &Limits) -> Used {
        Used {
            nodes: limits.get_alias_budget(self.nodes).unwrap_or(usize::MAX),
            bytes: limits
                .get_alias_byte_budget(self.bytes)
                .unwrap_or(usize::MAX),
        }
    }

    /// What the documents other than `doc` count.
    pub(super) fn others(&self, doc: usize) -> Used {
        self.ledger().others(doc)
    }

    /// [`Ledger::admit`] under the stream's budgets.
    pub(super) fn admit(&self, doc: usize, used: Used, limits: &Limits) -> Result<(), Exceeded> {
        self.ledger().admit(doc, used, self.budget(limits))
    }

    fn ledger(&self) -> MutexGuard<'_, Ledger> {
        // Every change to a ledger is complete or not made, so one left by
        // a panicking thread is as good as any.
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Default)]
struct Ledger {
    docs: BTreeMap<usize, Used>,
    total: Used,
}

impl Ledger {
    fn others(&self, doc: usize) -> Used {
        let own = self.docs.get(&doc).copied().unwrap_or_default();
        Used {
            nodes: self.total.nodes.saturating_sub(own.nodes),
            bytes: self.total.bytes.saturating_sub(own.bytes),
        }
    }

    /// Records that one read, patch or edit of `doc` counted `used`, if the
    /// stream stays within `budget`. Only what exceeds the document's largest
    /// so far is new, so this never refuses a repeat. Another thread may have
    /// counted since the operation began, so the check is made again here.
    ///
    /// # Errors
    ///
    /// Which of the two budgets would be exceeded.
    fn admit(&mut self, doc: usize, used: Used, budget: Used) -> Result<(), Exceeded> {
        let old = self.docs.get(&doc).copied().unwrap_or_default();
        let others = self.others(doc);
        if used.nodes > old.nodes && others.nodes.saturating_add(used.nodes) > budget.nodes {
            return Err(Exceeded::Nodes);
        }
        if used.bytes > old.bytes && others.bytes.saturating_add(used.bytes) > budget.bytes {
            return Err(Exceeded::Bytes);
        }
        let new = Used {
            nodes: old.nodes.max(used.nodes),
            bytes: old.bytes.max(used.bytes),
        };
        if new.nodes > 0 || new.bytes > 0 {
            self.docs.insert(doc, new);
            self.total = Used {
                nodes: others.nodes.saturating_add(new.nodes),
                bytes: others.bytes.saturating_add(new.bytes),
            };
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Exceeded {
    Nodes,
    Bytes,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_document_counts_its_largest_read() {
        let used = |nodes, bytes| Used { nodes, bytes };
        let budget = used(10, 100);
        let mut l = Ledger::default();
        for _ in 0..100 {
            l.admit(0, used(6, 60), budget).unwrap();
            l.admit(0, used(2, 20), budget).unwrap();
        }
        assert_eq!(l.others(1), used(6, 60));
        assert_eq!(l.admit(1, used(5, 0), budget), Err(Exceeded::Nodes));
        assert_eq!(l.admit(1, used(0, 41), budget), Err(Exceeded::Bytes));
        l.admit(1, used(4, 40), budget).unwrap();
        l.admit(0, used(6, 60), budget).unwrap();
        l.admit(2, used(0, 0), budget).unwrap();
        assert_eq!(l.others(2), used(10, 100));
    }
}
