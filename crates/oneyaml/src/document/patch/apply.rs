//! Applying RFC 6902 operations.

use super::locate::{Loc, locate, merged_error};
use super::textindex::Texts;
use super::{PatchError, PatchErrorKind, PatchOp, Pointer};
use crate::construct::budget::{Prior, Used, kept_text_budget_exceeded};
use crate::document::{Document, EditError, NodeId};
use crate::value::Value;

/// What one patch may write, and what it has written so far. The text a patch
/// copies is charged to the document's alias byte budget, because one short
/// operation can name a large value, and a few of them double the document
/// each time.
pub(super) struct Run {
    budget: Option<usize>,
    copied: usize,
    /// The nodes the copies write out from aliases, and how many the stream
    /// has room for, where its documents share the budgets.
    nodes: usize,
    node_budget: Option<usize>,
    /// Where the documents of a stream share the budget: this document, and
    /// what the stream was when the patch began.
    stream: Option<(usize, Prior)>,
    max_document: usize,
    /// The bytes of replaced text the patch may keep (`None`: any).
    kept: Option<usize>,
    /// The key indexes of the mappings the patch looks at.
    pub(super) texts: Texts,
}

/// How many times a copied byte counts against the alias byte budget.
const COPY_WEIGHT: usize = 3;

/// The length of the document's text in bytes.
fn document_len(doc: &Document) -> usize {
    doc.span().len()
}

impl Run {
    pub(super) fn new(doc: &Document) -> Self {
        let limits = doc.settings().get_limits();
        let len = document_len(doc);
        let stream = doc.shared_budget();
        let input = stream.map_or(len, |(_, p)| p.stream_bytes);
        Self {
            budget: limits.get_alias_byte_budget(input),
            copied: 0,
            nodes: 0,
            node_budget: stream.and_then(|(_, p)| limits.get_alias_budget(p.stream_nodes)),
            stream,
            max_document: limits.get_max_document_size(),
            // Never under twice the document, so that a budget lowered to
            // forbid aliases still lets a patch replace and remove.
            kept: limits
                .get_alias_byte_budget(len)
                .map(|budget| budget.max(len.saturating_mul(2))),
            texts: Texts::new(doc),
        }
    }

    /// Accounts for `bytes` about to be written by copying. A copied value is
    /// held in memory as a value while it is written, which takes several
    /// times its text, so each byte counts [`COPY_WEIGHT`] times against the
    /// alias byte budget: the budget then bounds the memory a patch of copies
    /// uses as well as the text it writes. Aliases written out count the same.
    fn charge(&mut self, bytes: usize) -> Result<(), PatchError> {
        self.copied = self
            .copied
            .saturating_add(bytes.saturating_mul(COPY_WEIGHT));
        match self.budget {
            Some(budget) if self.copied > 0 && self.copied > self.left(budget, 0) => {
                Err(PatchError::new(
                    PatchErrorKind::Limit,
                    format!(
                        "the patch copies too much: more than {budget} bytes of budget \
                     (Limits::alias_byte_budget), counting each copied byte {COPY_WEIGHT} times \
                     and aliases written out as copied{}",
                        if self.stream.is_some() {
                            "; the budget is for all documents of the stream together"
                        } else {
                            ""
                        }
                    ),
                ))
            }
            _ => Ok(()),
        }
    }

    /// Accounts for `nodes` about to be written out from aliases, where the
    /// documents of a stream share the node budget.
    fn charge_nodes(&mut self, nodes: usize) -> Result<(), PatchError> {
        self.nodes = self.nodes.saturating_add(nodes);
        let others = self.stream.map_or(0, |(_, p)| p.used.nodes);
        match self.node_budget {
            Some(budget) if nodes > 0 && self.nodes > budget.saturating_sub(others) => {
                Err(PatchError::new(
                    PatchErrorKind::Limit,
                    format!(
                        "the patch writes aliases out to more than {budget} nodes of budget \
                         (Limits::alias_budget); the budget is for all documents of the \
                         stream together"
                    ),
                ))
            }
            _ => Ok(()),
        }
    }

    /// What `budget` leaves after the other documents and `copied`.
    fn left(&self, budget: usize, copied: usize) -> usize {
        let others = self.stream.map_or(0, |(_, p)| p.used.bytes);
        budget.saturating_sub(others).saturating_sub(copied)
    }

    /// What the finished patch counts for its document.
    pub(super) fn used(&self) -> Used {
        Used {
            nodes: self.nodes,
            bytes: self.copied,
        }
    }

    /// Gives the next edit of `doc` what is left of the budget, for the
    /// indentation it writes.
    pub(super) fn arm(&self, doc: &mut Document) {
        doc.indent.patch = self.budget.map(|budget| {
            (
                budget,
                self.left(budget, self.copied),
                self.stream.is_some(),
            )
        });
        doc.indent.take();
    }

    /// A patch is undone as a whole, so the text its operations replace or
    /// move is kept until it ends: repeated operations hold many copies
    /// though the document does not grow. That text is held to the alias byte
    /// budget too, or twice the document where that is more, by itself: it
    /// is freed with the patch, so it is neither added to what the patch
    /// spent nor counted for a stream.
    pub(super) fn check_kept(&self, doc: &Document) -> Result<(), PatchError> {
        match self.kept {
            Some(kept) if doc.tree().group_replaced_bytes() > kept => {
                let e = kept_text_budget_exceeded(kept, doc.span());
                Err(EditError::rejected(&e).into())
            }
            _ => Ok(()),
        }
    }

    /// Counts the indentation that edit wrote, one byte for each space.
    pub(super) fn settle(&mut self, doc: &mut Document) {
        self.copied = self.copied.saturating_add(doc.indent.take());
        doc.indent.patch = None;
    }

    /// After a write: the document may not be longer than its size limit.
    pub(super) fn check_size(&self, doc: &Document) -> Result<(), PatchError> {
        if document_len(doc) > self.max_document {
            return Err(PatchError::new(
                PatchErrorKind::Limit,
                format!(
                    "the patched document is longer than {} bytes (Limits::max_document_size)",
                    self.max_document
                ),
            ));
        }
        Ok(())
    }
}

impl From<EditError> for PatchError {
    /// The patch error an edit-layer error stands for: an anchor still in use
    /// is [`PatchErrorKind::RefusedAlias`], a missing node or index is
    /// [`PatchErrorKind::Path`], a limit is [`PatchErrorKind::Limit`], and
    /// what the edit layer cannot do is [`PatchErrorKind::Edit`].
    fn from(e: EditError) -> Self {
        let (kind, message) = match &e {
            EditError::AnchorInUse { anchor, .. } => (
                PatchErrorKind::RefusedAlias,
                format!(
                    "the anchor `{}` is still used by an alias outside what the operation removes",
                    crate::error::segment(anchor)
                ),
            ),
            EditError::NotFound { .. }
            | EditError::NotAMapping { .. }
            | EditError::NotASequence { .. }
            | EditError::IndexOutOfBounds { .. } => (PatchErrorKind::Path, e.to_string()),
            EditError::Rejected { diagnostic } => {
                let limit = (2000..3000).contains(&diagnostic.code.get());
                (
                    if limit {
                        PatchErrorKind::Limit
                    } else {
                        PatchErrorKind::Invalid
                    },
                    e.to_string(),
                )
            }
            _ => (PatchErrorKind::Edit, e.to_string()),
        };
        PatchError::new(kind, message).caused_by(e)
    }
}

/// Applies `ops` in order to `doc`. The caller makes the whole of it atomic.
pub(super) fn apply_ops(doc: &mut Document, ops: &[PatchOp]) -> Result<Used, PatchError> {
    let mut run = Run::new(doc);
    apply_ops_in(doc, &mut run, ops)?;
    Ok(run.used())
}

/// [`apply_ops`] with the run given, so a test can look at what it counted.
pub(super) fn apply_ops_in(
    doc: &mut Document,
    run: &mut Run,
    ops: &[PatchOp],
) -> Result<(), PatchError> {
    for (i, op) in ops.iter().enumerate() {
        run.arm(doc);
        let done = apply_op(doc, run, op);
        run.settle(doc);
        done.and_then(|()| run.check_kept(doc))
            .map_err(|e| e.in_op(i, op.name()))?;
    }
    Ok(())
}

fn apply_op(doc: &mut Document, run: &mut Run, op: &PatchOp) -> Result<(), PatchError> {
    match op {
        PatchOp::Add { path, value } => {
            let to = Pointer::parse(path)?;
            add(doc, &mut run.texts, to.tokens(), value).map_err(|e| e.at_default(path))?;
            run.check_size(doc).map_err(|e| e.at_default(path))
        }
        PatchOp::Replace { path, value } => {
            let to = Pointer::parse(path)?;
            replace(doc, &mut run.texts, to.tokens(), value).map_err(|e| e.at_default(path))?;
            run.check_size(doc).map_err(|e| e.at_default(path))
        }
        PatchOp::Remove { path } => {
            let at = Pointer::parse(path)?;
            remove(doc, &mut run.texts, at.tokens()).map_err(|e| e.at_default(path))
        }
        PatchOp::Test { path, value } => {
            let at = Pointer::parse(path)?;
            test(doc, &mut run.texts, at.tokens(), value).map_err(|e| e.at_default(path))
        }
        PatchOp::Copy { from, path } => {
            let source = Pointer::parse(from)?;
            let to = Pointer::parse(path)?;
            copy(doc, run, source.tokens(), to.tokens()).map_err(|e| e.at_default(path))?;
            run.check_size(doc).map_err(|e| e.at_default(path))
        }
        PatchOp::Move { from, path } => {
            let source = Pointer::parse(from)?;
            let to = Pointer::parse(path)?;
            relocate(doc, run, source.tokens(), to.tokens()).map_err(|e| e.at_default(path))?;
            run.check_size(doc).map_err(|e| e.at_default(path))
        }
    }
}

// ---- the edits ----------------------------------------------------------

/// Replaces the node `id`, an alias node included, by `value`.
pub(super) fn replace_node(
    doc: &mut Document,
    texts: &mut Texts,
    id: NodeId,
    value: &Value,
) -> Result<(), PatchError> {
    texts.will_change(doc, id)?;
    doc.node_mut(id)?.set(value)?;
    Ok(())
}

/// Adds a new member `key` to the mapping `map`.
pub(super) fn insert_member(
    doc: &mut Document,
    texts: &mut Texts,
    map: NodeId,
    key: &str,
    value: &Value,
) -> Result<(), PatchError> {
    texts.will_insert(doc, map)?;
    let added = doc.node_mut(map)?.insert(key, value)?.id();
    texts.added(doc, map, added);
    Ok(())
}

/// The `add` operation at `tokens`.
fn add(
    doc: &mut Document,
    texts: &mut Texts,
    tokens: &[String],
    value: &Value,
) -> Result<(), PatchError> {
    let Some(last) = tokens.last() else {
        texts.reset();
        doc.set_root(value)?;
        return Ok(());
    };
    let Loc {
        node,
        merged,
        parent,
        ..
    } = locate(doc, tokens, true, texts)?;
    let parent = parent.ok_or_else(internal)?;
    if parent.is_map {
        if merged {
            // The member exists only in a merged-in mapping: adding it is
            // replacing it there.
            return Err(merged_error());
        }
        return match node {
            // Adding a member that is there replaces its value.
            Some(id) => replace_node(doc, texts, id, value),
            None => insert_member(doc, texts, parent.id, last, value),
        };
    }
    texts.sequence_changed();
    if parent.at_end {
        doc.node_mut(parent.id)?.push(value)?;
        return Ok(());
    }
    if node.is_none() {
        return Err(PatchError::new(
            PatchErrorKind::Path,
            "the index is past the end of the sequence",
        ));
    }
    doc.node_mut(parent.id)?.insert_at(parent.index, value)?;
    Ok(())
}

fn internal() -> PatchError {
    PatchError::new(
        PatchErrorKind::Edit,
        "internal error: a location has no parent",
    )
}

fn replace(
    doc: &mut Document,
    texts: &mut Texts,
    tokens: &[String],
    value: &Value,
) -> Result<(), PatchError> {
    if tokens.is_empty() {
        texts.reset();
        doc.set_root(value)?;
        return Ok(());
    }
    let loc = locate(doc, tokens, true, texts)?;
    if loc.merged {
        return Err(merged_error());
    }
    match loc.node {
        Some(id) => replace_node(doc, texts, id, value),
        None => Err(PatchError::new(
            PatchErrorKind::Path,
            "there is nothing to replace at the location",
        )),
    }
}

fn remove(doc: &mut Document, texts: &mut Texts, tokens: &[String]) -> Result<(), PatchError> {
    if tokens.is_empty() {
        return Err(PatchError::new(
            PatchErrorKind::Invalid,
            "the whole document cannot be removed; replace it instead",
        ));
    }
    let loc = locate(doc, tokens, true, texts)?;
    if loc.merged {
        return Err(merged_error());
    }
    match loc.node {
        Some(id) => remove_member(doc, texts, &loc, tokens.last().map(String::as_str), id),
        None => Err(PatchError::new(
            PatchErrorKind::Path,
            "there is nothing to remove at the location",
        )),
    }
}

/// Removes the value `id` (the member's value, found by `loc` for `token`) and
/// its key, and takes the key out of its mapping's index.
fn remove_member(
    doc: &mut Document,
    texts: &mut Texts,
    loc: &Loc,
    token: Option<&str>,
    id: NodeId,
) -> Result<(), PatchError> {
    remove_node(doc, texts, id)?;
    if let (Some(parent), Some(key), Some(token)) = (&loc.parent, loc.key, token) {
        if parent.is_map {
            texts.removed(parent.id, token, key);
        }
    }
    Ok(())
}

pub(super) fn remove_node(
    doc: &mut Document,
    texts: &mut Texts,
    id: NodeId,
) -> Result<(), PatchError> {
    texts.will_change(doc, id)?;
    // The removed text is dropped; what the edit layer returns is not needed.
    let _removed = doc.remove_node(id)?;
    Ok(())
}

/// The value at `tokens`, reading through aliases.
fn read(doc: &Document, texts: &mut Texts, tokens: &[String]) -> Result<Read, PatchError> {
    let loc = locate(doc, tokens, false, texts)?;
    let Some(id) = loc.node else {
        if tokens.is_empty() {
            return Ok(Read {
                value: Value::Null,
                size: 0,
                alias_nodes: 0,
            });
        }
        return Err(PatchError::new(
            PatchErrorKind::Path,
            "there is nothing at the location",
        ));
    };
    let node = doc.node(id)?.resolved();
    let size = node.span().len();
    let (value, expanded) = node.deserialize_alone_counting::<Value>().map_err(|e| {
        let kind = if e.kind() == crate::ErrorKind::Limit {
            PatchErrorKind::Limit
        } else {
            PatchErrorKind::Invalid
        };
        PatchError::new(kind, format!("the value cannot be read: {e}"))
    })?;
    // Reached through an alias, the whole value is written out from it.
    let alias_nodes = if loc.through_alias {
        value_nodes(&value)
    } else {
        expanded
    };
    Ok(Read {
        value,
        size,
        alias_nodes,
    })
}

/// A value read to be compared or copied.
struct Read {
    value: Value,
    /// The length in bytes of the source text it was read from.
    size: usize,
    /// The nodes of it that aliases stand for.
    alias_nodes: usize,
}

/// The nodes of a value. Iterative, as [`value_bytes`].
fn value_nodes(value: &Value) -> usize {
    let mut total = 0usize;
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            Value::Sequence(items) => stack.extend(items.iter()),
            Value::Mapping(m) => stack.extend(m.iter().flat_map(|(k, x)| [k, x])),
            Value::Tagged(t) => {
                stack.push(&t.value);
                continue;
            }
            _ => {}
        }
        total = total.saturating_add(1);
    }
    total
}

fn test(
    doc: &Document,
    texts: &mut Texts,
    tokens: &[String],
    expected: &Value,
) -> Result<(), PatchError> {
    // A value that cannot be read (a limit, a tag that does not resolve) is an
    // error of its own kind; one that reads differently is a failed test.
    let actual = read(doc, texts, tokens)?.value;
    if &actual == expected {
        Ok(())
    } else {
        Err(PatchError::new(
            PatchErrorKind::Test,
            "the value at the location is not the expected value",
        ))
    }
}

/// An estimate of the bytes a value takes written out: the length of its text
/// and a few bytes for each node. Iterative: a value can nest as deep as its
/// builder allowed.
fn value_bytes(value: &Value) -> usize {
    let mut total = 0usize;
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        let own = match v {
            Value::Null => 4,
            Value::Bool(_) => 5,
            Value::Number(_) => 8,
            Value::String(s) => s.len().saturating_add(1),
            Value::Sequence(items) => {
                stack.extend(items.iter());
                2
            }
            Value::Mapping(m) => {
                for (k, x) in m.iter() {
                    stack.push(k);
                    stack.push(x);
                }
                2
            }
            Value::Tagged(t) => {
                stack.push(&t.value);
                t.tag.to_string().len()
            }
        };
        total = total.saturating_add(own);
    }
    total
}

fn copy(
    doc: &mut Document,
    run: &mut Run,
    from: &[String],
    to: &[String],
) -> Result<(), PatchError> {
    // Copying a value onto its own mapping key changes nothing. Onto its own
    // sequence index it is an add (RFC 6902 section 4.5): a second copy goes
    // there.
    if from == to && !parent_is_sequence(doc, &mut run.texts, from)? {
        read(doc, &mut run.texts, from)?;
        return Ok(());
    }
    // Charge the source text before reading the value, so a refused copy costs
    // little, then what writing aliases out adds to it.
    let size = source_size(doc, &mut run.texts, from)?;
    run.charge(size)?;
    let read = read(doc, &mut run.texts, from)?;
    run.charge_nodes(read.alias_nodes)?;
    let value = read.value;
    run.charge(value_bytes(&value).saturating_sub(size))?;
    run.arm(doc);
    add(doc, &mut run.texts, to, &value)
}

/// The length of the source text at `tokens` (the node the pointer names,
/// aliases followed), without reading its value.
fn source_size(doc: &Document, texts: &mut Texts, tokens: &[String]) -> Result<usize, PatchError> {
    let loc = locate(doc, tokens, false, texts)?;
    let Some(id) = loc.node else {
        if tokens.is_empty() {
            return Ok(0);
        }
        return Err(PatchError::new(
            PatchErrorKind::Path,
            "there is nothing at the location",
        ));
    };
    Ok(doc.node(id)?.resolved().span().len())
}

/// Whether the location's parent is a sequence (false for the whole document).
fn parent_is_sequence(
    doc: &Document,
    texts: &mut Texts,
    tokens: &[String],
) -> Result<bool, PatchError> {
    if tokens.is_empty() {
        return Ok(false);
    }
    Ok(locate(doc, tokens, false, texts)?
        .parent
        .is_some_and(|p| !p.is_map))
}

fn relocate(
    doc: &mut Document,
    run: &mut Run,
    from: &[String],
    to: &[String],
) -> Result<(), PatchError> {
    // A value cannot go into itself (RFC 6902 section 4.4).
    if to.len() > from.len() && to.starts_with(from) {
        return Err(PatchError::new(
            PatchErrorKind::Invalid,
            "a value cannot be moved into itself",
        ));
    }
    // The source is removed, so nothing on the way to it may be an alias.
    let source = locate(doc, from, true, &mut run.texts)?;
    if source.merged {
        return Err(merged_error());
    }
    let Some(source_id) = source.node else {
        if from.is_empty() && to.is_empty() {
            return Ok(());
        }
        return Err(PatchError::new(
            PatchErrorKind::Path,
            "there is nothing to move at the source",
        ));
    };
    if from == to {
        return Ok(());
    }
    if from.is_empty() {
        // The whole document goes somewhere inside itself.
        return Err(PatchError::new(
            PatchErrorKind::Invalid,
            "a value cannot be moved into itself",
        ));
    }
    // Only used to choose the order. A destination that does not exist yet
    // may exist once the source is gone (a sequence index counts from what is
    // left), and add reports a real error.
    let destination = locate(doc, to, true, &mut run.texts).ok();
    let Read {
        value,
        size,
        alias_nodes,
    } = read(doc, &mut run.texts, from)?;
    run.charge_nodes(alias_nodes)?;
    run.charge(value_bytes(&value).saturating_sub(size))?;
    run.arm(doc);
    // The RFC removes first. When both places are in mappings and the
    // destination is not above the source, writing first gives the same result
    // without leaving a mapping empty (and so `{}`) in between.
    let above = to.len() <= from.len() && from.starts_with(to);
    let write_first = !above
        && destination
            .as_ref()
            .and_then(|d| d.parent.as_ref())
            .is_some_and(|p| p.is_map)
        && source.parent.as_ref().is_some_and(|p| p.is_map);
    let token = from.last().map(String::as_str);
    if write_first {
        add(doc, &mut run.texts, to, &value)?;
        remove_member(doc, &mut run.texts, &source, token, source_id)
    } else {
        remove_member(doc, &mut run.texts, &source, token, source_id)?;
        add(doc, &mut run.texts, to, &value)
    }
}
