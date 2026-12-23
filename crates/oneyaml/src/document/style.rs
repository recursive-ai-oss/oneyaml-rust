//! The styles a caller asks for when an edit writes a value: the public
//! request types, which node of the value each one is for, and whether a
//! node already is written as asked.

use std::collections::HashMap;
use std::sync::Arc;

use oneyaml_core::{Path, PathSegment};

use super::ScalarStyle;
use crate::resolve::{Resolved, Resolver, Style as ResolveStyle, TagInput};
use crate::value::Value;

/// How one node of a value an edit writes should be laid out.
///
/// The scalar styles apply to strings, [`Block`](NodeStyle::Block) and
/// [`Flow`](NodeStyle::Flow) to sequences and mappings. A style is a
/// request: it never changes the value written, and a style that cannot
/// hold the value falls back to one that can. It is never an error.
///
/// - a scalar style that cannot hold the string (or cannot be written where
///   the string goes) falls back to the nearest one that can: plain to
///   quoted, single-quoted to double-quoted, literal and folded to
///   double-quoted;
/// - `null`, booleans and numbers are always written plain, so that they
///   stay what they are;
/// - a block collection inside a flow collection is written in flow style,
///   as is an empty collection (`[]`, `{}`);
/// - a style for the other kind of node is ignored;
/// - where the document cannot take the value as asked (for example next to
///   comments), some or all of the styles are dropped. Which ones may change
///   between releases. A styled edit is refused only where the plain edit is.
///
/// See [`NodeMut::set_styled`](crate::NodeMut::set_styled), and
/// [`StyleRequest`] to style the nodes inside a collection.
///
/// ```
/// use oneyaml::{Document, NodeStyle};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut doc = Document::parse("name: 'web'\n")?;
/// let mut root = doc.root_mut()?;
/// root.insert_styled("tier", "front", NodeStyle::Plain)?;
/// root.insert_styled("motd", "hi\nthere\n", NodeStyle::Literal)?;
/// // Plain, `123` would be a number, so the string keeps quotes.
/// root.insert_styled("build", "123", NodeStyle::Plain)?;
/// // A number is never quoted.
/// root.insert_styled("port", 80, NodeStyle::DoubleQuoted)?;
/// assert_eq!(
///     doc.to_string(),
///     "name: 'web'\ntier: front\nmotd: |\n  hi\n  there\nbuild: '123'\nport: 80\n"
/// );
/// # Ok(())
/// # }
/// ```
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeStyle {
    /// An unquoted scalar, where the document reads the text as that
    /// string: `yes` can be plain in a YAML 1.2 document, `123` cannot.
    Plain,
    /// A `'…'` scalar.
    SingleQuoted,
    /// A `"…"` scalar.
    DoubleQuoted,
    /// A `|` block scalar.
    Literal,
    /// A `>` block scalar.
    Folded,
    /// A block collection, one entry or item per line.
    Block,
    /// A flow collection, `[…]` or `{…}`.
    Flow,
}

impl NodeStyle {
    /// The scalar style asked for, if this is one.
    pub(crate) fn scalar(self) -> Option<ScalarStyle> {
        match self {
            Self::Plain => Some(ScalarStyle::Plain),
            Self::SingleQuoted => Some(ScalarStyle::SingleQuoted),
            Self::DoubleQuoted => Some(ScalarStyle::DoubleQuoted),
            Self::Literal => Some(ScalarStyle::Literal),
            Self::Folded => Some(ScalarStyle::Folded),
            Self::Block | Self::Flow => None,
        }
    }
}

impl From<ScalarStyle> for NodeStyle {
    fn from(style: ScalarStyle) -> Self {
        match style {
            ScalarStyle::Plain => Self::Plain,
            ScalarStyle::SingleQuoted => Self::SingleQuoted,
            ScalarStyle::DoubleQuoted => Self::DoubleQuoted,
            ScalarStyle::Literal => Self::Literal,
            ScalarStyle::Folded => Self::Folded,
        }
    }
}

/// The styles of one styled edit: a [`NodeStyle`] for the value itself
/// and for any node inside it, each named by its path within the value.
///
/// Every styled method takes `impl Into<StyleRequest>`, so a single
/// [`NodeStyle`] can be passed as it is to style the value itself. The
/// request owns its data. Build one with [`StyleRequest::at`], or collect it
/// from `(Path, NodeStyle)` pairs.
///
/// In a path, the empty path is the value itself; a key segment names a
/// mapping entry by a string key, or else by the key the document reads that
/// text as when it is a plain scalar (`"80"` and `"0x50"` also find the key
/// `80`); an index segment names a sequence item, or the integer key of a
/// mapping. A path that names nothing in the value is ignored. When a node is
/// named twice, the later style wins. Only values are styled: mapping keys
/// are written as by the unstyled edit.
///
/// ```
/// use oneyaml::{Document, NodeStyle, StyleRequest, path};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut doc = Document::parse("jobs:\n  build: {}\n")?;
/// let steps = StyleRequest::new()
///     .at(path![1], NodeStyle::Literal)
///     .at(path![2], NodeStyle::DoubleQuoted);
/// doc.get_mut("jobs")?
///     .insert_styled("test", ["a", "b\nc\n", "d"], steps)?;
/// assert_eq!(
///     doc.to_string(),
///     "jobs:\n  build: {}\n  test:\n    - a\n    - |\n      b\n      c\n    - \"d\"\n",
/// );
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyleRequest {
    rules: Vec<(Path, NodeStyle)>,
}

impl StyleRequest {
    /// A request for no particular style.
    #[must_use]
    pub const fn new() -> Self {
        Self { rules: Vec::new() }
    }

    /// Adds `style` for the node at `path` within the written value
    /// (`Path::new()`: the value itself).
    #[must_use]
    pub fn at(mut self, path: Path, style: NodeStyle) -> Self {
        self.rules.push((path, style));
        self
    }

    /// Whether no style is asked for.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Whether writing as asked can need the document's indentation: a block
    /// scalar, which a value alone need not call for.
    pub(crate) fn needs_layout(&self) -> bool {
        self.rules
            .iter()
            .any(|(_, s)| matches!(s, NodeStyle::Literal | NodeStyle::Folded))
    }

    /// The style asked for the value itself.
    pub(crate) fn root(&self) -> Option<NodeStyle> {
        self.rules
            .iter()
            .rev()
            .find(|(p, _)| p.is_empty())
            .map(|(_, s)| *s)
    }

    /// The paths named, with their styles, in the order given.
    pub(crate) fn rules(&self) -> &[(Path, NodeStyle)] {
        &self.rules
    }
}

impl From<NodeStyle> for StyleRequest {
    fn from(style: NodeStyle) -> Self {
        Self::new().at(Path::new(), style)
    }
}

impl From<ScalarStyle> for StyleRequest {
    fn from(style: ScalarStyle) -> Self {
        Self::from(NodeStyle::from(style))
    }
}

impl FromIterator<(Path, NodeStyle)> for StyleRequest {
    fn from_iter<I: IntoIterator<Item = (Path, NodeStyle)>>(rules: I) -> Self {
        Self {
            rules: rules.into_iter().collect(),
        }
    }
}

/// The request of the edit in progress, with the rules its document reads
/// scalars by (which say what key a path segment names).
#[derive(Clone)]
pub(super) struct Styles {
    pub(super) request: Arc<StyleRequest>,
    pub(super) resolver: Resolver,
}

/// A request resolved against one value being written: one style for each
/// node named, by the node's address. The value is borrowed for as long as
/// the hints are, so an address names one node.
pub(super) struct Hints<'r, 'v> {
    styles: HashMap<usize, NodeStyle>,
    /// Each node named, once, with a path that names it.
    nodes: HashMap<usize, (&'r Path, &'v Value)>,
}

fn address(v: &Value) -> usize {
    std::ptr::from_ref(v).addr()
}

impl<'r, 'v> Hints<'r, 'v> {
    /// Cost: the sum of the path lengths, never the size of the value.
    pub(super) fn new(styles: &'r Styles, value: &'v Value) -> Self {
        let mut hints = Self {
            styles: HashMap::new(),
            nodes: HashMap::new(),
        };
        // In the order given, so the later of two rules for a node wins,
        // however each one spells its path.
        for (path, style) in styles.request.rules() {
            let Some(node) = value_at(value, path, &styles.resolver) else {
                continue;
            };
            hints.styles.insert(address(node), *style);
            hints.nodes.insert(address(node), (path, node));
            // A tagged node's content is written apart from its tag.
            if let Value::Tagged(t) = node {
                hints.styles.insert(address(&t.value), *style);
            }
        }
        hints
    }

    /// The style asked for `v`, a node of the value the hints were made for.
    pub(super) fn get(&self, v: &Value) -> Option<NodeStyle> {
        self.styles.get(&address(v)).copied()
    }

    /// Each node named, with a path to it and the style it gets.
    pub(super) fn nodes(&self) -> impl Iterator<Item = (&'r Path, &'v Value, NodeStyle)> {
        self.nodes
            .values()
            .filter_map(|&(path, v)| Some((path, v, self.get(v)?)))
    }
}

/// The node of `value` at `path`.
fn value_at<'v>(value: &'v Value, path: &Path, resolver: &Resolver) -> Option<&'v Value> {
    path.segments()
        .iter()
        .try_fold(value, |v, segment| match (v.untag_ref(), segment) {
            (Value::Sequence(s), PathSegment::Index(i)) => s.get(*i),
            (Value::Mapping(m), PathSegment::Index(i)) => {
                m.get(&Value::from(u64::try_from(*i).ok()?))
            }
            (Value::Mapping(m), PathSegment::Key(k)) => m
                .get(&Value::from(k.as_str()))
                .or_else(|| m.get(&typed_key(k, resolver)?)),
            _ => None,
        })
}

/// What a plain scalar `text` is when it is not a string: the other keys a
/// key segment can name.
pub(super) fn typed_key(text: &str, resolver: &Resolver) -> Option<Value> {
    match resolver
        .resolve_scalar(TagInput::Absent, ResolveStyle::Plain, text)
        .ok()?
    {
        Resolved::Null => Some(Value::Null),
        Resolved::Bool(b) => Some(Value::Bool(b)),
        Resolved::Number(n) => Some(Value::Number(n)),
        _ => None,
    }
}
