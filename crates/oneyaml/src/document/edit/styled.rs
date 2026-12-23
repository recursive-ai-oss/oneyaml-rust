//! The edit methods that take a style for what they write, and inserting a
//! mapping entry at a position.
//!
//! A styled method hands its request to the document for the length of the
//! edit; the edit then runs as its unstyled form does, and the writer of new
//! text reads the request.

use std::sync::Arc;

use oneyaml_core::Path;
use oneyaml_syntax::tree::{Node as TreeNode, SyntaxKind};
use serde::Serialize;

use super::super::indent::over_budget;
use super::super::style::{Hints, NodeStyle, StyleRequest, Styles, typed_key};
use super::{Document, EditError, NodeId, NodeMut, NodeRef, Payload, to_value, unsupported};
use crate::document::key::{self, AsKey, KeyArg};
use crate::document::view::KeyQuery;
use crate::resolve::Resolver;
use crate::value::Value;

impl NodeMut<'_> {
    /// Makes `edit` of `value` with `style` in force, and without it when
    /// that is refused: a style is never a reason to refuse an edit.
    fn styled<T: ?Sized + Serialize, R>(
        &mut self,
        value: &T,
        style: StyleRequest,
        edit: impl Fn(&mut Self, &Value) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        // Converted before the styles are set: the caller's `Serialize` can
        // panic, and must not leave them on the document.
        let value = to_value(value, self.doc)?;
        // (A handle to nothing: the edit reports it.)
        let resolver = self.doc.node(self.id).ok().map(NodeRef::resolver);
        if let (false, Some(resolver)) = (style.is_empty(), resolver) {
            self.doc.styles = Some(Styles {
                request: Arc::new(style),
                resolver,
            });
            let result = edit(self, &value);
            self.doc.styles = None;
            if result.as_ref().map_or_else(over_budget, |_| true) {
                return result;
            }
        }
        edit(self, &value)
    }

    /// [`NodeMut::set`], writing `value` in the style asked for.
    ///
    /// The text reads back as exactly `value`, whatever the style: see
    /// [`NodeStyle`](crate::NodeStyle) for what a style that cannot hold a
    /// value falls back to, and [`StyleRequest`] to style the nodes inside
    /// a collection. An empty request is [`NodeMut::set`].
    ///
    /// Setting a node to the value it already has changes no byte when it
    /// is already written as asked. Otherwise the value is rewritten, as by
    /// any replacement: comments inside a rewritten collection go with the
    /// old text.
    ///
    /// ```
    /// use oneyaml::{Document, NodeStyle};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut doc = Document::parse("run: make # build\n")?;
    /// let mut run = doc.get_mut("run")?;
    /// run.set_styled("make\nmake test\n", NodeStyle::Folded)?;
    /// assert_eq!(doc.to_string(), "run: > # build\n  make\n\n  make test\n");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`NodeMut::set`].
    pub fn set_styled<T: Serialize>(
        &mut self,
        value: T,
        style: impl Into<StyleRequest>,
    ) -> Result<&mut Self, EditError> {
        self.styled(&value, style.into(), |n, v| n.set(v).map(drop))?;
        Ok(self)
    }

    /// [`NodeMut::insert`], writing `value` in the style asked for (see
    /// [`NodeMut::set_styled`]). An existing entry's value is replaced; its
    /// key stays as written.
    ///
    /// ```
    /// use oneyaml::{Document, NodeStyle};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut doc = Document::parse("name: api\n")?;
    /// let mut root = doc.root_mut()?;
    /// root.insert_styled("ports", [80, 443], NodeStyle::Flow)?;
    /// root.insert_styled("image", "nginx", NodeStyle::SingleQuoted)?;
    /// assert_eq!(doc.to_string(), "name: api\nports: [80, 443]\nimage: 'nginx'\n");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`NodeMut::insert`].
    pub fn insert_styled<K: AsKey, T: Serialize>(
        &mut self,
        key: K,
        value: T,
        style: impl Into<StyleRequest>,
    ) -> Result<NodeMut<'_>, EditError> {
        let id = self.styled(&value, style.into(), |n, v| n.insert_id(&key::arg(&key), v))?;
        Ok(self.at(id))
    }

    /// Inserts a new entry before entry `index` of this mapping (`index` =
    /// the number of entries appends), laid out like its siblings. Returns
    /// a handle to the value.
    ///
    /// The entry must be new: unlike [`NodeMut::insert`], which replaces
    /// the value of an existing key where it stands, a key this mapping
    /// already has an entry for is refused with [`EditError::KeyExists`]
    /// and nothing changes, because the position asked for could not be
    /// honoured. A key that is only merged in (`<<`) gets an own, shadowing
    /// entry. To move an entry use [`NodeMut::move_entry`].
    ///
    /// Comments stay with their owners: the new entry goes above the comment
    /// lines that belong to entry `index`.
    ///
    /// ```
    /// use oneyaml::Document;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut doc = Document::parse("name: api\n# public\nport: 80\n")?;
    /// let mut root = doc.root_mut()?;
    /// root.insert_entry_at(1, "image", "nginx")?;
    /// assert_eq!(doc.to_string(), "name: api\nimage: nginx\n# public\nport: 80\n");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`EditError::KeyExists`]; [`EditError::IndexOutOfBounds`] past the
    /// number of entries; otherwise as [`NodeMut::insert`].
    pub fn insert_entry_at<K: AsKey, T: Serialize>(
        &mut self,
        index: usize,
        key: K,
        value: T,
    ) -> Result<NodeMut<'_>, EditError> {
        let id = self.insert_entry_id(index, &key::arg(&key), &value)?;
        Ok(self.at(id))
    }

    /// [`NodeMut::insert_entry_at`], writing `value` in the style asked for
    /// (see [`NodeMut::set_styled`]).
    ///
    /// ```
    /// use oneyaml::{Document, NodeStyle};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut doc = Document::parse("b: 2\n")?;
    /// let mut root = doc.root_mut()?;
    /// root.insert_entry_at_styled(0, "a", "1", NodeStyle::DoubleQuoted)?;
    /// assert_eq!(doc.to_string(), "a: \"1\"\nb: 2\n");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`NodeMut::insert_entry_at`].
    pub fn insert_entry_at_styled<K: AsKey, T: Serialize>(
        &mut self,
        index: usize,
        key: K,
        value: T,
        style: impl Into<StyleRequest>,
    ) -> Result<NodeMut<'_>, EditError> {
        let id = self.styled(&value, style.into(), |n, v| {
            n.insert_entry_id(index, &key::arg(&key), v)
        })?;
        Ok(self.at(id))
    }

    fn insert_entry_id<T: ?Sized + Serialize>(
        &mut self,
        index: usize,
        key: &KeyArg<'_>,
        value: &T,
    ) -> Result<NodeId, EditError> {
        let v = to_value(value, self.doc)?;
        let map = self.mapping()?;
        if key.is_collection() {
            return Err(unsupported("inserting an entry whose key is a collection"));
        }
        let at = Path::new().with_key(key.label());
        let exists = self
            .target()?
            .as_mapping()
            .ok_or(EditError::NotAMapping { at: Path::new() })?
            .own_value_of(KeyQuery::of(key))
            .is_some();
        if exists {
            return Err(EditError::KeyExists { at });
        }
        let place = self.position(index, true)?;
        let new = match key.as_str() {
            Some(k) => self.doc.op_insert(map, Some(k), place, Payload::Value(&v)),
            None => {
                let k = key.to_value();
                self.doc.op_insert(map, None, place, Payload::Entry(&k, &v))
            }
        }
        .map_err(|e| e.located(&at))?;
        Ok(NodeId(new))
    }

    /// [`NodeMut::push`], writing `value` in the style asked for (see
    /// [`NodeMut::set_styled`]).
    ///
    /// ```
    /// use oneyaml::{Document, NodeStyle};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut doc = Document::parse("- a\n")?;
    /// let mut root = doc.root_mut()?;
    /// root.push_styled("b", NodeStyle::SingleQuoted)?;
    /// assert_eq!(doc.to_string(), "- a\n- 'b'\n");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`NodeMut::push`].
    pub fn push_styled<T: Serialize>(
        &mut self,
        value: T,
        style: impl Into<StyleRequest>,
    ) -> Result<NodeMut<'_>, EditError> {
        let id = self.styled(&value, style.into(), |n, v| n.push(v).map(|h| h.id()))?;
        Ok(self.at(id))
    }

    /// [`NodeMut::insert_at`], writing `value` in the style asked for (see
    /// [`NodeMut::set_styled`]).
    ///
    /// ```
    /// use oneyaml::{Document, NodeStyle};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut doc = Document::parse("- b\n")?;
    /// let mut root = doc.root_mut()?;
    /// root.insert_at_styled(0, [1, 2], NodeStyle::Flow)?;
    /// assert_eq!(doc.to_string(), "- [1, 2]\n- b\n");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`NodeMut::insert_at`].
    pub fn insert_at_styled<T: Serialize>(
        &mut self,
        index: usize,
        value: T,
        style: impl Into<StyleRequest>,
    ) -> Result<NodeMut<'_>, EditError> {
        let id = self.styled(&value, style.into(), |n, v| {
            n.insert_at(index, v).map(|h| h.id())
        })?;
        Ok(self.at(id))
    }

    /// [`NodeMut::replace_at`], writing `value` in the style asked for (see
    /// [`NodeMut::set_styled`]).
    ///
    /// ```
    /// use oneyaml::{Document, NodeStyle};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut doc = Document::parse("- a\n- b\n")?;
    /// let mut root = doc.root_mut()?;
    /// root.replace_at_styled(1, "c\n", NodeStyle::Literal)?;
    /// assert_eq!(doc.to_string(), "- a\n- |\n  c\n");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`NodeMut::replace_at`].
    pub fn replace_at_styled<T: Serialize>(
        &mut self,
        index: usize,
        value: T,
        style: impl Into<StyleRequest>,
    ) -> Result<NodeMut<'_>, EditError> {
        let id = self.styled(&value, style.into(), |n, v| {
            n.replace_at(index, v).map(|h| h.id())
        })?;
        Ok(self.at(id))
    }
}

impl Document {
    /// Whether the styles of the edit in progress call for the document's
    /// layout.
    pub(super) fn styles_need_layout(&self) -> bool {
        self.styles
            .as_ref()
            .is_some_and(|s| s.request.needs_layout())
    }

    /// The style asked for the value of the edit in progress.
    pub(super) fn root_style(&self) -> Option<NodeStyle> {
        self.styles.as_ref().and_then(|s| s.request.root())
    }

    /// Whether node `n`, which means `v`, already is written as the edit in
    /// progress asks (true when it asks for nothing). Each node named is
    /// looked at once: O(`n` and the request).
    pub(super) fn written_as_requested(&self, n: TreeNode<'_>, v: &Value) -> bool {
        let Some(styles) = self.styles.as_ref() else {
            return true;
        };
        // Where nothing can be written (a schema with no output), the node
        // stays as it is.
        let Ok(render) = self.render(None, false, false) else {
            return true;
        };
        Hints::new(styles, v).nodes().all(|(path, value, style)| {
            let Some(node) = node_at(NodeRef::new(self, n), path, &styles.resolver) else {
                return true;
            };
            let in_flow = node.tree_node().ancestors().any(|a| is_flow(a.kind()));
            match (value.untag_ref(), style.scalar()) {
                (Value::String(text), Some(want)) => node
                    .as_scalar()
                    .is_none_or(|s| render.is_written(text, want, s.style(), in_flow)),
                (Value::Sequence(_) | Value::Mapping(_), None) => {
                    let empty = match value.untag_ref() {
                        Value::Sequence(s) => s.is_empty(),
                        Value::Mapping(m) => m.is_empty(),
                        _ => false,
                    };
                    let flow = in_flow || style == NodeStyle::Flow;
                    empty || is_flow(node.tree_node().kind()) == flow
                }
                _ => true,
            }
        })
    }
}

fn is_flow(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::FlowMapping | SyntaxKind::FlowSequence | SyntaxKind::FlowPair
    )
}

/// The node below `node` at `path`, matching keys as a [`StyleRequest`]
/// path does.
fn node_at<'d>(node: NodeRef<'d>, path: &Path, resolver: &Resolver) -> Option<NodeRef<'d>> {
    use oneyaml_core::PathSegment;
    path.segments()
        .iter()
        .try_fold(node, |n, segment| match segment {
            PathSegment::Index(i) => match n.as_mapping() {
                Some(m) => m.get(Value::from(u64::try_from(*i).ok()?)),
                None => n.get_index(*i),
            },
            PathSegment::Key(k) => n
                .get(k.as_str())
                .or_else(|| n.get(&typed_key(k, resolver)?)),
            _ => None,
        })
}
