//! The styles a caller asks for when an edit writes a value: the public
//! request types, which node of the value each one is for, and whether a
//! node already is written as asked.

use std::collections::HashMap;

use oneyaml_core::{Path, PathSegment};

use super::ScalarStyle;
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
/// - a style for the other kind of node is ignored.
///
/// See [`NodeMut::set_styled`](crate::NodeMut::set_styled), and
/// [`StyleRequest`] to style the nodes inside a collection.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeStyle {
    /// An unquoted scalar, where the document reads the text as that
    /// string. A `yes` in a YAML 1.2 document can be plain, although a new
    /// string written without a style is quoted for older readers.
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
/// request owns its data.
///
/// In a path, the empty path is the value itself; a key segment names a
/// mapping entry by a string key, or by a number, boolean or `null` key
/// written that way (`"80"` also finds the key `80`); an index segment
/// names a sequence item, or the integer key of a mapping. A path that names
/// nothing in the value is ignored. When a node is named twice, the later
/// style wins. Only values are styled: mapping keys are written as by the
/// unstyled edit.
///
/// ```
/// use oneyaml::{Document, NodeStyle, StyleRequest, path};
///
/// let mut doc = Document::parse("jobs:\n  build: {}\n").unwrap();
/// let steps = StyleRequest::new()
///     .at(path![1], NodeStyle::Literal)
///     .at(path![2], NodeStyle::DoubleQuoted);
/// doc.get_mut("jobs")
///     .unwrap()
///     .insert_styled("test", ["a", "b\nc\n", "d"], steps)
///     .unwrap();
/// assert_eq!(
///     doc.to_string(),
///     "jobs:\n  build: {}\n  test:\n    - a\n    - |\n      b\n      c\n    - \"d\"\n",
/// );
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

/// A request resolved against one value being written: the style of each
/// node named, by the node's address. The value is borrowed for as long as
/// the hints are, so an address names one node.
pub(super) struct Hints<'v> {
    styles: HashMap<usize, NodeStyle>,
    value: core::marker::PhantomData<&'v Value>,
}

fn address(v: &Value) -> usize {
    std::ptr::from_ref(v).addr()
}

impl<'v> Hints<'v> {
    /// Cost: the sum of the path lengths, never the size of the value.
    pub(super) fn new(request: &StyleRequest, value: &'v Value) -> Self {
        let mut styles = HashMap::new();
        for (path, style) in request.rules() {
            let Some(node) = value_at(value, path) else {
                continue;
            };
            styles.insert(address(node), *style);
            // A tagged node's content is written apart from its tag.
            if let Value::Tagged(t) = node {
                styles.insert(address(&t.value), *style);
            }
        }
        Self {
            styles,
            value: core::marker::PhantomData,
        }
    }

    /// The style asked for `v`, a node of the value the hints were made for.
    pub(super) fn get(&self, v: &Value) -> Option<NodeStyle> {
        self.styles.get(&address(v)).copied()
    }
}

/// The node of `value` at `path`.
pub(super) fn value_at<'v>(value: &'v Value, path: &Path) -> Option<&'v Value> {
    path.segments()
        .iter()
        .try_fold(value, |v, segment| match (v.untag_ref(), segment) {
            (Value::Sequence(s), PathSegment::Index(i)) => s.get(*i),
            (Value::Mapping(m), PathSegment::Index(i)) => {
                m.get(&Value::from(u64::try_from(*i).ok()?))
            }
            (Value::Mapping(m), PathSegment::Key(k)) => m
                .get(&Value::from(k.as_str()))
                .or_else(|| m.get(&typed_key(k)?)),
            _ => None,
        })
}

/// The number, boolean or `null` written `text`, the other keys a key
/// segment can name.
pub(super) fn typed_key(text: &str) -> Option<Value> {
    Some(match text {
        "null" => Value::Null,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => match (text.parse::<i64>(), text.parse::<u64>()) {
            (Ok(i), _) => Value::from(i),
            (_, Ok(u)) => Value::from(u),
            _ => Value::from(text.parse::<f64>().ok()?),
        },
    })
}
