//! Writing new nodes for the edit layer.
//!
//! Block text comes from the serializer's own emitter (`crate::emit`), so
//! a new node is laid out exactly as `to_string` lays it out, with the
//! every-reader-safe scalar rules: the value is written as the one
//! entry (or item) of a root collection and the lines after the first are
//! shifted to the target column. YAML block indentation is relative, so a
//! uniform shift keeps its meaning (a literal block's indentation
//! indicator counts from its parent's indentation, which moves with it).
//!
//! Multi-line strings are `|` block scalars wherever
//! the context permits"); where it does not (the syntax layer refuses the
//! splice), the edit layer asks again with [`Render::one_line`], which
//! writes them double-quoted in flow style.
//!
//! Flow text (for flow collections) is written here, iteratively, with
//! the same scalar rules; strings that plain flow text cannot hold are
//! quoted.
//!
//! Line breaks (2026-09-28): new text uses the document's
//! own break, and re-indenting treats CR, LF and CRLF alike (YAML 1.2.2
//! section 5.4 `b-break`), keeping each break as written.

use std::cell::Cell;

use oneyaml_core::{Emit, Limits, QuoteStyle, Settings, Span, code};
use oneyaml_syntax::event::Chomping;

use super::edit::too_large;
use super::indent::{self, Allowance, Meter, indentation};
use super::style::{Hints, Styles};
use super::{EditError, NodeStyle, ScalarStyle};
use crate::emit::scalar::{self, BlockIndent, Quote, Rules, Style};
use crate::emit::{Start, emit_document_styled, output_rules};
use crate::value::{Mapping, MappingIter, Value};

/// The output rules for one edit: the document's settings, with the
/// indentation and sequence placement inferred from the context.
pub(super) struct Render<'m> {
    rules: Rules,
    limits: Limits,
    double: bool,
    /// The document's line break.
    nl: &'static str,
    /// Multi-line strings as one-line flow text (the fallback).
    one_line: bool,
    /// The styles the caller asked for.
    styles: Option<Styles>,
    /// What a refusal for size points at.
    at: Span,
    /// The indentation it may write.
    allowance: Allowance,
    /// The indentation of the text last written, when it is summed.
    written: Option<&'m Meter>,
}

/// How far rendered text may pass `Limits::max_document_size` before it is
/// given up: a little of it (a stand-in key, brackets) is not inserted.
const SIZE_SLACK: usize = 1024;

/// How the block scalar being replaced is written: what a new block scalar
/// in its place keeps.
pub(super) struct BlockStyle {
    /// Folded (`>`), else literal (`|`).
    pub(super) folded: bool,
    pub(super) chomping: Chomping,
    /// The indentation indicator, if the old header had one.
    pub(super) indicator: Option<u8>,
    /// Column of the old content lines.
    pub(super) content: usize,
    /// Column of the key or dash that holds the scalar.
    pub(super) parent: usize,
}

/// The flow writer's explicit stack.
enum Task<'a> {
    Node(&'a Value),
    Key(&'a Value),
    Text(&'static str),
    Seq(std::slice::Iter<'a, Value>, bool),
    Map(MappingIter<'a>, bool),
}

fn unrepresentable(what: &str) -> EditError {
    EditError::rejected(&crate::Error::new(
        code::UNREPRESENTABLE_VALUE,
        what.to_owned(),
        None,
    ))
}

/// Longest implicit key (YAML 1.2.2 §7.4.2).
const MAX_IMPLICIT_KEY: usize = 1024;

impl<'m> Render<'m> {
    /// `emit` is the inferred layout; `settings` are checked for
    /// output (`Y1012`, `Y1017`) as the serializer checks them.
    pub(super) fn new(
        settings: &Settings,
        emit: &Emit,
        nl: &'static str,
    ) -> Result<Self, EditError> {
        output_rules(settings).map_err(|e| EditError::rejected(&e))?;
        let rules = Rules::new(emit, settings).map_err(|e| EditError::rejected(&e))?;
        let limits = settings.get_limits().clone();
        let max = limits.get_max_document_size().saturating_add(SIZE_SLACK);
        Ok(Self {
            rules: rules.with_max_output(max),
            limits,
            double: emit.get_quote_style() == QuoteStyle::Double,
            nl,
            one_line: false,
            styles: None,
            at: Span::empty(0),
            allowance: Allowance::UNBOUNDED,
            written: None,
        })
    }

    /// The renderer of an edit that may indent as `allowance` says, noting
    /// what it wrote in `meter`.
    pub(super) fn budgeted(mut self, allowance: Allowance, meter: &'m Meter) -> Self {
        self.rules = self.rules.with_max_indent(allowance.room);
        self.allowance = allowance;
        self.written = Some(meter);
        self
    }

    /// Takes `spaces` of indentation from the allowance, refused if they do
    /// not fit. The count replaces that of an earlier text, which this one is
    /// written instead of.
    pub(super) fn claim(&self, spaces: usize) -> Result<(), EditError> {
        if spaces > self.allowance.room {
            return Err(indent::refuse(self.allowance, self.at));
        }
        if let Some(meter) = self.written {
            meter.note(spaces);
        }
        Ok(())
    }

    /// Claims the indentation of `text` with its lines after the first moved
    /// `by` to the right, and `first` for its first line.
    pub(super) fn charge(&self, text: &str, by: usize, first: usize) -> Result<(), EditError> {
        // Not worth counting when no text of this length could pass.
        let most = text.len().saturating_mul(by.saturating_add(1));
        if !self.allowance.summed && most.saturating_add(first) <= self.allowance.room {
            return Ok(());
        }
        let spaces = indentation(text, |n| n.saturating_add(by));
        self.claim(spaces.saturating_add(first))
    }

    /// The renderer whose size refusals point at `at`.
    pub(super) fn at(mut self, at: Span) -> Self {
        self.at = at;
        self
    }

    /// The renderer of new content that goes in beside `kept` bytes of text
    /// which stay: only the rest of the size limit is left for it.
    pub(super) fn beside(mut self, kept: usize) -> Self {
        let room = self.rules.max_output().saturating_sub(kept);
        self.rules = self.rules.with_max_output(room.max(SIZE_SLACK));
        self
    }

    /// Refuses text of `len` bytes if no document within the size limit can
    /// hold it. Block indentation repeats on every line, so a small value can
    /// write a text many times its size: it is given up as soon as it is
    /// too long, never built in full and then refused.
    pub(super) fn check_size(&self, len: usize) -> Result<(), EditError> {
        if len > self.rules.max_output() {
            return Err(too_large(self.at));
        }
        Ok(())
    }

    /// [`shift`], refused before it is built if it would be too long or
    /// indented too far. `first` is the column the first line goes at, when
    /// the caller indents it.
    fn shift(&self, text: &str, by: usize, first: usize) -> Result<String, EditError> {
        self.charge(text, by, first)?;
        // Its length is worked out only where it could be too long.
        if text.len().saturating_mul(by.saturating_add(1)) > self.rules.max_output() {
            self.check_size(shifted_len(text, by))?;
        }
        Ok(shift(text, by))
    }

    /// The renderer for a string that replaces a node: plain unless the
    /// document's schema reads the text as another type.
    pub(super) fn schema_floor(mut self) -> Self {
        self.rules = self.rules.for_edit();
        self
    }

    /// The renderer for a new string that copies the quote style of its
    /// siblings (`key` for a mapping key, `value` for any other string).
    pub(super) fn with_quotes(self, key: Option<Quote>, value: Option<Quote>) -> Self {
        Self {
            rules: self.rules.with_quotes(key, value),
            ..self
        }
    }

    /// The renderer for the keys of new entries: plain unless the
    /// document's schema reads the text as another type.
    pub(super) fn schema_floor_keys(mut self) -> Self {
        self.rules = self.rules.for_edit_keys();
        self
    }

    /// The renderer for a styled edit.
    pub(super) fn with_styles(mut self, styles: Option<Styles>) -> Self {
        self.styles = styles;
        self
    }

    /// The styles asked for the nodes of `value`, which is about to be
    /// written.
    fn hints<'r, 'v>(&'r self, value: &'v Value) -> Option<Hints<'r, 'v>> {
        self.styles.as_ref().map(|s| Hints::new(s, value))
    }

    /// The text of the block-context node `v` where its requested style
    /// differs from what the emitter writes by itself.
    fn styled_text(
        &self,
        hints: &Hints<'_, '_>,
        v: &Value,
        block: BlockIndent,
    ) -> Result<Option<String>, EditError> {
        let Some(style) = hints.get(v) else {
            return Ok(None);
        };
        Ok(match (v, style.scalar()) {
            (Value::String(s), Some(want)) => {
                // The one-line fallback writes no block scalars.
                let block = (!self.one_line).then_some(block);
                let mut out = String::new();
                self.rules.write_requested(&mut out, s, want, block);
                Some(out)
            }
            (Value::Sequence(s), None) if style == NodeStyle::Flow && !s.is_empty() => {
                // (A refusal, for size above all, is never a reason to
                // write the node in another style.)
                Some(self.flow_with(v, Some(hints))?)
            }
            (Value::Mapping(m), None) if style == NodeStyle::Flow && !m.is_empty() => {
                Some(self.flow_with(v, Some(hints))?)
            }
            _ => None,
        })
    }

    /// Whether a scalar written `current` already is what asking for `want`
    /// for the string `text` gives.
    pub(super) fn is_written(
        &self,
        text: &str,
        want: ScalarStyle,
        current: ScalarStyle,
        in_flow: bool,
    ) -> bool {
        // (Where the node's indentation would be; any one digit will do.)
        let block = (!in_flow).then_some(BlockIndent {
            content: 2,
            indicator: Some(2),
        });
        let written = self.rules.requested_style(text, want, block);
        // A plain string that cannot be plain keeps whichever quotes it has.
        let quotes = [ScalarStyle::SingleQuoted, ScalarStyle::DoubleQuoted];
        current == written
            || (want == ScalarStyle::Plain
                && written != ScalarStyle::Plain
                && quotes.contains(&current))
    }

    /// The fallback renderer: multi-line strings as one-line flow text.
    pub(super) fn one_line(mut self) -> Self {
        self.one_line = true;
        self
    }

    /// Whether `v` is written as one-line flow text.
    fn flat(&self, v: &Value) -> bool {
        self.one_line && multiline(v)
    }

    /// `v` as a root node, without the final line break.
    pub(super) fn root(&self, v: &Value) -> Result<String, EditError> {
        if self.flat(v) {
            return self.flow(v);
        }
        let text = self.emit_root(v, v)?;
        self.charge(&text, 0, 0)?;
        Ok(text)
    }

    /// The emitter's text for `v` as a root document, without the final
    /// line break — except when that break is the last line of a keep
    /// (`|+`) block scalar's content (the text then ends with an empty
    /// line, `|+⏎  x⏎⏎`): it is part of the value, and callers add no
    /// other break to text that ends its line.
    ///
    /// `target` is the node of `v` that requested styles are for.
    fn emit_root(&self, v: &Value, target: &Value) -> Result<String, EditError> {
        let mut out = String::new();
        let hints = self.hints(target);
        // The emitter takes text or nothing: a refusal is kept for after.
        let refused = Cell::new(None);
        let styled = |v: &Value, block| {
            let text = self.styled_text(hints.as_ref()?, v, block);
            text.unwrap_or_else(|e| {
                refused.set(Some(e));
                None
            })
        };
        emit_document_styled(
            &mut out,
            v,
            &self.rules,
            &self.limits,
            Start::First,
            hints.is_some().then_some(&styled),
        )
        .map_err(|e| EditError::rejected(&e))?;
        if let Some(e) = refused.take() {
            return Err(e);
        }
        self.check_size(out.len())?;
        // Cut short past the indentation allowed: refused before it is
        // copied. (The callers count what they move it to.)
        if out.len() > self.allowance.room {
            self.charge(&out, 0, 0)?;
        }
        // Fuzz finding E7: popping that break wrote
        // `"x\n\n"` as `|+⏎  x⏎`, which reads `"x\n"`. The emitter writes
        // an empty last line only for a keep scalar's trailing breaks.
        if out.ends_with('\n') && !out.ends_with("\n\n") {
            out.pop();
        }
        if self.nl != "\n" {
            // The emitter writes LF; every LF it writes is a line break
            // (an escaped one is written `\n`, two characters).
            out = out.replace('\n', self.nl);
            self.check_size(out.len())?;
        }
        Ok(out)
    }

    /// The text after `key:` for a value whose entry starts at `col`
    /// (begins with a space or a line break).
    pub(super) fn after_key(&self, v: &Value, col: usize) -> Result<String, EditError> {
        if self.flat(v) {
            return Ok(format!(" {}", self.flow(v)?));
        }
        let mut m = Mapping::new();
        m.insert(Value::from("x"), v.clone());
        let root = Value::Mapping(m);
        let text = self.emit_root(&root, only_value(&root)?)?;
        let rest = text.strip_prefix("x:").ok_or(EditError::Internal)?;
        self.shift(rest, col, 0)
    }

    /// The text after `-` for an item whose `-` is at `col`.
    pub(super) fn after_dash(&self, v: &Value, col: usize) -> Result<String, EditError> {
        if self.flat(v) {
            return Ok(format!(" {}", self.flow(v)?));
        }
        let root = Value::Sequence(vec![v.clone()].into());
        let text = self.emit_root(&root, only_value(&root)?)?;
        let rest = text.strip_prefix('-').ok_or(EditError::Internal)?;
        self.shift(rest, col, 0)
    }

    /// A block mapping entry `key: value` at `col` (first line unindented).
    pub(super) fn entry(&self, key: &Value, v: &Value, col: usize) -> Result<String, EditError> {
        if self.flat(key) || self.flat(v) {
            self.claim(col)?;
            return self.flow_entry(key, v);
        }
        let mut m = Mapping::new();
        m.insert(key.clone(), v.clone());
        let root = Value::Mapping(m);
        self.shift(&self.emit_root(&root, only_value(&root)?)?, col, col)
    }

    /// A block sequence item `- value` at `col` (first line unindented).
    pub(super) fn item(&self, v: &Value, col: usize) -> Result<String, EditError> {
        if self.flat(v) {
            self.claim(col)?;
            return Ok(format!("- {}", self.flow(v)?));
        }
        let root = Value::Sequence(vec![v.clone()].into());
        let text = self.emit_root(&root, only_value(&root)?)?;
        self.shift(&text, col, col)
    }

    /// `v` on its own line at `col` (first line unindented).
    pub(super) fn own(&self, v: &Value, col: usize) -> Result<String, EditError> {
        if self.flat(v) {
            self.claim(col)?;
            return self.flow(v);
        }
        self.shift(&self.root(v)?, col, col)
    }

    /// A flow mapping entry `key: value`.
    pub(super) fn flow_entry(&self, key: &Value, v: &Value) -> Result<String, EditError> {
        let mut m = Mapping::new();
        m.insert(key.clone(), v.clone());
        let root = Value::Mapping(m);
        let hints = self.hints(only_value(&root)?);
        let text = self.flow_with(&root, hints.as_ref())?;
        let inner = text
            .strip_prefix('{')
            .and_then(|t| t.strip_suffix('}'))
            .ok_or(EditError::Internal)?;
        Ok(inner.to_owned())
    }

    /// A key as an implicit key (one line), in block or flow context.
    pub(super) fn key(&self, key: &str, flow: bool) -> Result<String, EditError> {
        let mut out = String::new();
        let ok = if flow {
            self.flow_string(&mut out, key, true);
            out.len() <= MAX_IMPLICIT_KEY && !out.contains('\n')
        } else {
            self.rules.write_implicit_key(&mut out, key, None)
        };
        if ok {
            Ok(out)
        } else {
            Err(EditError::Unsupported {
                at: oneyaml_core::Path::new(),
                reason: "a key too long or multi-line for an implicit key",
            })
        }
    }

    /// `text` written in the scalar style `style` when that style holds it
    /// exactly and the every-reader-safe rule allows it (style inference:
    /// keep how the document wrote the scalar); `None` otherwise.
    pub(super) fn keep_style(&self, text: &str, style: ScalarStyle) -> Option<String> {
        let block = BlockIndent {
            content: 0,
            indicator: None,
        };
        let chosen = self.rules.string_style(text, block);
        let st = match (style, chosen) {
            (
                ScalarStyle::DoubleQuoted,
                Style::Plain | Style::Single | Style::Double | Style::Literal,
            ) => Style::Double,
            (ScalarStyle::SingleQuoted, Style::Plain | Style::Single) => Style::Single,
            // A line break is written as the escape, on the line of the value it replaces.
            (ScalarStyle::SingleQuoted | ScalarStyle::Plain, Style::Literal) => Style::Double,
            (ScalarStyle::Plain, Style::Plain) if !text.contains([',', '[', ']', '{', '}']) => {
                Style::Plain
            }
            _ => return None,
        };
        let mut out = String::new();
        self.rules.write_string(&mut out, text, st, block);
        Some(out)
    }

    /// `text` as a block scalar in the style of the one it replaces: the text
    /// after `key:` (or `-`) without its leading space, the content lines at
    /// the old content's indentation `content`. `parent` is the column of the
    /// key (or dash), which an indentation indicator counts from.
    ///
    /// The chomping indicator changes only as far as the value needs: strip
    /// holds no final line break, clip exactly one, keep one or more. Folded
    /// text writes a line break between lines of text as an empty line,
    /// because a single break folds to a space.
    ///
    /// `None` when a block scalar cannot hold the text (it needs escapes, or
    /// has no content); the caller then writes it as any other string.
    pub(super) fn block_scalar(
        &self,
        text: &str,
        old: &BlockStyle,
    ) -> Result<Option<String>, EditError> {
        self.block_text(text, old).transpose()
    }

    /// [`Render::block_scalar`], with its early returns.
    fn block_text(&self, text: &str, old: &BlockStyle) -> Option<Result<String, EditError>> {
        let content = text.trim_end_matches('\n');
        if content.is_empty() || !scalar::block_text_ok(text) || self.one_line {
            return None;
        }
        let breaks = text.len().saturating_sub(content.len());
        let chomp = match (old.chomping, breaks) {
            (Chomping::Strip, 0) | (Chomping::Clip, 1) | (Chomping::Keep, 1..) => old.chomping,
            (_, 0) => Chomping::Strip,
            (_, 1) => Chomping::Clip,
            _ => Chomping::Keep,
        };
        let indent = old.content.checked_sub(old.parent).filter(|d| *d > 0)?;
        let first = content.split('\n').find(|l| !l.is_empty())?;
        let needs = first.starts_with(' ');
        let digit = match old.indicator {
            Some(d) => Some(d),
            None if needs => Some(u8::try_from(indent).ok()?),
            None => None,
        };
        if digit.is_some_and(|d| !(1..=9).contains(&d) || usize::from(d) != indent) {
            return None;
        }
        let lines: Vec<&str> = if old.folded {
            scalar::folded_lines(content)
        } else {
            content.split('\n').collect()
        };
        // The text is the lines times the indentation each: more than the
        // document may hold is never built (a long text under a deeply
        // indented block would multiply), the caller writes it another way.
        let nl = self.nl.len();
        let mut size = 3usize.checked_add(breaks.checked_mul(nl)?)?;
        for l in &lines {
            size = size.checked_add(nl)?;
            if !l.is_empty() {
                size = size.checked_add(old.content)?.checked_add(l.len())?;
            }
        }
        if size > self.limits.get_max_document_size() {
            return None;
        }
        // Refused, not written another way: see `indent::over_budget`.
        let spaces = lines
            .iter()
            .filter(|l| !l.is_empty())
            .map(|l| {
                let own = l.len().saturating_sub(l.trim_start_matches(' ').len());
                old.content.saturating_add(own)
            })
            .fold(0, usize::saturating_add);
        if let Err(e) = self.claim(spaces) {
            return Some(Err(e));
        }
        let mut out = String::with_capacity(size);
        out.push(if old.folded { '>' } else { '|' });
        if let Some(d) = digit {
            out.push(char::from(b'0'.saturating_add(d)));
        }
        match chomp {
            Chomping::Strip => out.push('-'),
            Chomping::Keep => out.push('+'),
            _ => {}
        }
        for l in lines {
            out.push_str(self.nl);
            if !l.is_empty() {
                out.extend(std::iter::repeat_n(' ', old.content));
                out.push_str(l);
            }
        }
        if chomp == Chomping::Keep {
            for _ in 0..breaks {
                out.push_str(self.nl);
            }
        }
        Some(Ok(out))
    }

    /// `v` as one line of flow text, with an explicit stack (no recursion),
    /// bounded by `max_depth` first.
    pub(super) fn flow(&self, v: &Value) -> Result<String, EditError> {
        self.flow_with(v, self.hints(v).as_ref())
    }

    /// [`Render::flow`] under already resolved styles.
    fn flow_with(&self, v: &Value, hints: Option<&Hints<'_, '_>>) -> Result<String, EditError> {
        v.check_depth(&self.limits)
            .map_err(|e| EditError::rejected(&e.into_error()))?;
        let mut out = String::new();
        let mut stack = vec![Task::Node(v)];
        while let Some(t) = stack.pop() {
            self.check_size(out.len())?;
            match t {
                Task::Text(s) => out.push_str(s),
                Task::Node(v) => self.flow_node(&mut out, v, hints, &mut stack)?,
                Task::Key(k) => {
                    let scalar = !matches!(k.untag_ref(), Value::Sequence(_) | Value::Mapping(_));
                    if scalar {
                        let start = out.len();
                        match k {
                            Value::String(s) => self.flow_string(&mut out, s, true),
                            _ => self.flow_node(&mut out, k, None, &mut stack)?,
                        }
                        if out.len().saturating_sub(start) > MAX_IMPLICIT_KEY {
                            out.insert_str(start, "? ");
                        }
                    } else {
                        // A collection key: explicit, as the emitter does.
                        out.push_str("? ");
                        self.flow_node(&mut out, k, None, &mut stack)?;
                    }
                }
                Task::Seq(mut it, first) => match it.next() {
                    Some(x) => {
                        if !first {
                            out.push_str(", ");
                        }
                        stack.push(Task::Seq(it, false));
                        stack.push(Task::Node(x));
                    }
                    None => out.push(']'),
                },
                Task::Map(mut it, first) => match it.next() {
                    Some((k, x)) => {
                        if !first {
                            out.push_str(", ");
                        }
                        stack.push(Task::Map(it, false));
                        stack.push(Task::Node(x));
                        stack.push(Task::Text(": "));
                        stack.push(Task::Key(k));
                    }
                    None => out.push('}'),
                },
            }
        }
        self.check_size(out.len())?;
        Ok(out)
    }

    fn flow_node<'a>(
        &self,
        out: &mut String,
        v: &'a Value,
        hints: Option<&Hints<'_, '_>>,
        stack: &mut Vec<Task<'a>>,
    ) -> Result<(), EditError> {
        let (tag, content) = match v {
            Value::Tagged(t) => (Some(t.tag.parts()), &t.value),
            other => (None, other),
        };
        if let Some(tag) = tag {
            if scalar::write_tag(out, tag).is_err() {
                return Err(unrepresentable(
                    "a tag with no spec-valid form that reads back as the same tag",
                ));
            }
            out.push(' ');
            match content {
                other if self.rules.tag_takes(tag, other) => {}
                Value::Tagged(_) => {
                    return Err(unrepresentable(
                        "a tagged value inside a tagged value: a YAML node has one tag",
                    ));
                }
                _ => {
                    return Err(unrepresentable(
                        "a custom-tagged non-string scalar: it always reads back as a string",
                    ));
                }
            }
        }
        match content {
            Value::Null => scalar::write_null(out),
            Value::Bool(b) => scalar::write_bool(out, *b),
            Value::Number(n) => self
                .rules
                .write_number(out, n)
                .map_err(|e| EditError::rejected(&e))?,
            Value::String(s) => {
                let want = hints.and_then(|h| h.get(content));
                match want.and_then(NodeStyle::scalar) {
                    Some(want) => self.rules.write_requested(out, s, want, None),
                    None => self.flow_string(out, s, false),
                }
            }
            Value::Sequence(s) => {
                if s.is_empty() {
                    out.push_str("[]");
                } else {
                    out.push('[');
                    stack.push(Task::Seq(s.iter(), true));
                }
            }
            Value::Mapping(m) => {
                if m.is_empty() {
                    out.push_str("{}");
                } else {
                    out.push('{');
                    stack.push(Task::Map(m.iter(), true));
                }
            }
            Value::Tagged(_) => return Err(EditError::Internal),
        }
        Ok(())
    }

    /// A string in flow context: the every-reader-safe choice, with plain
    /// text that holds a flow indicator quoted and literal blocks written
    /// double-quoted (one line).
    fn flow_string(&self, out: &mut String, s: &str, key: bool) {
        let block = BlockIndent {
            content: 0,
            indicator: None,
        };
        let style = match self.rules.string_style_for(s, block, key) {
            Style::Literal => Style::Double,
            Style::Plain if s.contains([',', '[', ']', '{', '}']) => {
                if self.double {
                    Style::Double
                } else {
                    Style::Single
                }
            }
            other => other,
        };
        self.rules.write_string(out, s, style, block);
    }
}

/// The value of the one-entry collection `root`.
fn only_value(root: &Value) -> Result<&Value, EditError> {
    match root {
        Value::Mapping(m) => m.iter().next().map(|(_, v)| v),
        Value::Sequence(s) => s.get(0),
        _ => None,
    }
    .ok_or(EditError::Internal)
}

/// Whether `v` holds a multi-line string, which the emitter writes as a
/// literal block. A loop, not recursion.
pub(super) fn multiline(v: &Value) -> bool {
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        match v {
            Value::String(s) => {
                if s.contains('\n') {
                    return true;
                }
            }
            Value::Sequence(s) => stack.extend(s.iter()),
            Value::Mapping(m) => {
                for (k, x) in m.iter() {
                    stack.push(k);
                    stack.push(x);
                }
            }
            Value::Tagged(t) => stack.push(&t.value),
            _ => {}
        }
    }
    false
}

/// The lines of `text` with the break that ends each (`""` for the last):
/// CR, LF and CRLF alike (section 5.4 `b-break`). An iterator: a list of
/// short lines would take several times the memory of the text.
fn lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some(i) = text.find(['\n', '\r']) else {
            rest = None;
            return Some((text, ""));
        };
        let len = if text.get(i..).is_some_and(|t| t.starts_with("\r\n")) {
            2
        } else {
            1
        };
        let end = i.saturating_add(len);
        rest = Some(text.get(end..).unwrap_or(""));
        Some((text.get(..i).unwrap_or(""), text.get(i..end).unwrap_or("")))
    })
}

/// The length of [`shift`]`(text, by)`.
pub(super) fn shifted_len(text: &str, by: usize) -> usize {
    let shifted = lines(text).skip(1).filter(|(l, _)| !l.is_empty()).count();
    text.len().saturating_add(shifted.saturating_mul(by))
}

/// The length of [`reindent`]`(text, from, to)`, where it has a result.
pub(super) fn reindented_len(text: &str, from: usize, to: usize) -> usize {
    if from <= to {
        return shifted_len(text, to.saturating_sub(from));
    }
    let by = from.saturating_sub(to);
    lines(text)
        .enumerate()
        .map(|(i, (line, brk))| {
            let t = line.trim_start_matches(' ');
            let len = if i == 0 {
                line.len()
            } else if line.len().saturating_sub(t.len()) >= by {
                line.len().saturating_sub(by)
            } else if t.is_empty() {
                0
            } else {
                t.len().saturating_add(to)
            };
            len.saturating_add(brk.len())
        })
        .fold(0, usize::saturating_add)
}

/// Shifts every non-empty line after the first right by `by` spaces.
pub(super) fn shift(text: &str, by: usize) -> String {
    if by == 0 || !text.contains(['\n', '\r']) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for (i, (line, brk)) in lines(text).enumerate() {
        if i > 0 && !line.is_empty() {
            out.extend(std::iter::repeat_n(' ', by));
        }
        out.push_str(line);
        out.push_str(brk);
    }
    out
}

/// Moves the lines after the first from column `from` to column `to`;
/// comment and blank lines with too little indentation are moved to the
/// new column. `None` when a content line would have to move left past
/// its own indentation.
pub(super) fn reindent(text: &str, from: usize, to: usize) -> Option<String> {
    if from <= to {
        return Some(shift(text, to.saturating_sub(from)));
    }
    let by = from.saturating_sub(to);
    let mut out = String::with_capacity(text.len());
    for (i, (line, brk)) in lines(text).enumerate() {
        if i == 0 {
            out.push_str(line);
            out.push_str(brk);
            continue;
        }
        let t = line.trim_start_matches(' ');
        let lead = line.len().saturating_sub(t.len());
        if lead >= by {
            out.push_str(line.get(by..)?);
        } else {
            if !(t.is_empty() || t.starts_with('#')) {
                return None;
            }
            if !t.is_empty() {
                out.extend(std::iter::repeat_n(' ', to));
                out.push_str(t);
            }
        }
        out.push_str(brk);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn shifting_and_reindenting() {
        assert_eq!(shift("a:\n  b: 1\n\n  c", 2), "a:\n    b: 1\n\n    c");
        assert_eq!(shift("a", 4), "a");
        assert_eq!(reindent("a:\n    b", 2, 0).unwrap(), "a:\n  b");
        assert_eq!(reindent("a:\n# c\n    b", 2, 0).unwrap(), "a:\n# c\n  b");
        assert_eq!(reindent("a:\n b", 4, 0), None);
        assert_eq!(reindent("a:\n b", 0, 2).unwrap(), "a:\n   b");
        // Section 5.4: CR and CRLF are line breaks too, each kept as written.
        assert_eq!(shift("a:\r  b\r\n  c", 2), "a:\r    b\r\n    c");
        assert_eq!(reindent("b:\r  c: 1", 2, 0).unwrap(), "b:\rc: 1");
        assert_eq!(reindent("b:\r c: 1", 4, 0), None);
    }

    #[test]
    fn flow_text() {
        let r = Render::new(&Settings::new(), &Emit::new(), "\n").unwrap();
        let v: Value =
            crate::from_str("{a: [1, 'x,y', null], b: {}, 'c d': [], e: \"l1\\nl2\"}").unwrap();
        assert_eq!(
            r.flow(&v).unwrap(),
            "{a: [1, 'x,y', null], b: {}, c d: [], e: \"l1\\nl2\"}"
        );
        let k: Value = crate::from_str("? [1]\n: 2").unwrap();
        assert_eq!(r.flow(&k).unwrap(), "{? [1]: 2}");
        let t: Value = crate::from_str("!t {a: !u x}").unwrap();
        assert_eq!(r.flow(&t).unwrap(), "!t {a: !u x}");
        let bad = Value::Tagged(Box::new(crate::TaggedValue {
            tag: crate::Tag::new("!t"),
            value: Value::from(1),
        }));
        assert!(matches!(r.flow(&bad), Err(EditError::Rejected { .. })));
    }
}
