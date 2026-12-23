//! What the documents of one parsed stream have counted against the alias
//! budgets they share (`Limits::get_alias_budgets_per_stream`).
//!
//! Each document counts the largest amount any single read or patch of it
//! has counted, and the stream's total is the sum of those, so reading a
//! document again adds nothing.

use std::collections::BTreeMap;

use crate::construct::budget::Used;

#[derive(Debug, Default)]
pub(super) struct Ledger {
    docs: BTreeMap<usize, Used>,
    total: Used,
    /// The largest stream the budgets have been computed for: an edit that
    /// shortens the text never takes back what was already granted.
    given: Given,
}

/// The nodes and bytes of a stream, which the shared budgets grow with.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Given {
    pub(super) nodes: usize,
    pub(super) bytes: usize,
}

impl Ledger {
    /// The size the budgets are for, now that the stream is `now`.
    pub(super) fn given(&mut self, now: Given) -> Given {
        self.given.nodes = self.given.nodes.max(now.nodes);
        self.given.bytes = self.given.bytes.max(now.bytes);
        self.given
    }

    /// What the documents other than `doc` count.
    pub(super) fn others(&self, doc: usize) -> Used {
        let own = self.docs.get(&doc).copied().unwrap_or_default();
        Used {
            nodes: self.total.nodes.saturating_sub(own.nodes),
            bytes: self.total.bytes.saturating_sub(own.bytes),
        }
    }

    /// Records that one read or patch of `doc` counted `used`, if the stream
    /// stays within `budget`. Only what exceeds the document's largest so far
    /// is new, so this never refuses a repeat. Another thread may have
    /// counted since this read began, so the check is made again here.
    ///
    /// # Errors
    ///
    /// Which of the two budgets would be exceeded.
    pub(super) fn admit(&mut self, doc: usize, used: Used, budget: Used) -> Result<(), Exceeded> {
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
        let given = |nodes, bytes| Given { nodes, bytes };
        assert_eq!(l.given(given(5, 7)).nodes, 5);
        assert_eq!(l.given(given(3, 9)).nodes, 5);
        assert_eq!(l.given(given(0, 0)).bytes, 9);
    }
}
