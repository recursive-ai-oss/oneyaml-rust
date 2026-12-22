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

use super::super::style::{StyleRequest, typed_key, value_at};
use super::{Document, EditError, NodeId, NodeMut, NodeRef, Payload, to_value, unsupported};
use crate::document::key::{self, AsKey, KeyArg};
use crate::document::view::KeyQuery;
use crate::value::Value;

impl NodeMut<'_> {
    /// Runs `edit` with `style` in force.
    fn styled<R>(
        &mut self,
        style: StyleRequest,
        edit: impl FnOnce(&mut Self) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        self.doc.styles = (!style.is_empty()).then(|| Arc::new(style));
        let result = edit(self);
        self.doc.styles = None;
        result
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
    /// let mut doc = Document::parse("run: make # build\n").unwrap();
    /// let mut run = doc.get_mut("run").unwrap();
    /// run.set_styled("make\nmake test\n", NodeStyle::Folded).unwrap();
    /// assert_eq!(doc.to_string(), "run: > # build\n  make\n\n  make test\n");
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
        self.styled(style.into(), |n| n.set(value).map(|_| ()))?;
        Ok(self)
    }

    /// [`NodeMut::insert`], writing `value` in the style asked for (see
    /// [`NodeMut::set_styled`]). An existing entry's value is replaced; its
    /// key stays as written.
    ///
    /// ```
    /// use oneyaml::{Document, NodeStyle};
    ///
    /// let mut doc = Document::parse("name: api\n").unwrap();
    /// let mut root = doc.root_mut().unwrap();
    /// root.insert_styled("ports", [80, 443], NodeStyle::Flow).unwrap();
    /// root.insert_styled("image", "nginx", NodeStyle::SingleQuoted).unwrap();
    /// assert_eq!(doc.to_string(), "name: api\nports: [80, 443]\nimage: 'nginx'\n");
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
        let id = self.styled(style.into(), |n| n.insert_id(&key::arg(&key), &value))?;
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
    /// honoured. A key that is only merged in (`<<`) gets an
    /// own, shadowing entry. To move an entry use [`NodeMut::move_entry`].
    ///
    /// ```
    /// use oneyaml::Document;
    ///
    /// let mut doc = Document::parse("name: api\nport: 80\n").unwrap();
    /// let mut root = doc.root_mut().unwrap();
    /// root.insert_entry_at(1, "image", "nginx").unwrap();
    /// assert_eq!(doc.to_string(), "name: api\nimage: nginx\nport: 80\n");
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
    /// let mut doc = Document::parse("b: 2\n").unwrap();
    /// let mut root = doc.root_mut().unwrap();
    /// root.insert_entry_at_styled(0, "a", "1", NodeStyle::DoubleQuoted).unwrap();
    /// assert_eq!(doc.to_string(), "a: \"1\"\nb: 2\n");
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
        let id = self.styled(style.into(), |n| {
            n.insert_entry_id(index, &key::arg(&key), &value)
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
    /// let mut doc = Document::parse("- a\n").unwrap();
    /// let mut root = doc.root_mut().unwrap();
    /// root.push_styled("b", NodeStyle::SingleQuoted).unwrap();
    /// assert_eq!(doc.to_string(), "- a\n- 'b'\n");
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
        let id = self.styled(style.into(), |n| n.push(value).map(|h| h.id()))?;
        Ok(self.at(id))
    }

    /// [`NodeMut::insert_at`], writing `value` in the style asked for (see
    /// [`NodeMut::set_styled`]).
    ///
    /// ```
    /// use oneyaml::{Document, NodeStyle};
    ///
    /// let mut doc = Document::parse("- b\n").unwrap();
    /// let mut root = doc.root_mut().unwrap();
    /// root.insert_at_styled(0, [1, 2], NodeStyle::Flow).unwrap();
    /// assert_eq!(doc.to_string(), "- [1, 2]\n- b\n");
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
        let id = self.styled(style.into(), |n| n.insert_at(index, value).map(|h| h.id()))?;
        Ok(self.at(id))
    }

    /// [`NodeMut::replace_at`], writing `value` in the style asked for (see
    /// [`NodeMut::set_styled`]).
    ///
    /// ```
    /// use oneyaml::{Document, NodeStyle};
    ///
    /// let mut doc = Document::parse("- a\n- b\n").unwrap();
    /// let mut root = doc.root_mut().unwrap();
    /// root.replace_at_styled(1, "c\n", NodeStyle::Literal).unwrap();
    /// assert_eq!(doc.to_string(), "- a\n- |\n  c\n");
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
        let id = self.styled(style.into(), |n| n.replace_at(index, value).map(|h| h.id()))?;
        Ok(self.at(id))
    }
}

impl Document {
    /// Whether the styles of the edit in progress call for the document's
    /// layout.
    pub(super) fn styles_need_layout(&self) -> bool {
        self.styles
            .as_deref()
            .is_some_and(StyleRequest::needs_layout)
    }

    /// The style asked for the value of the edit in progress.
    pub(super) fn root_style(&self) -> Option<super::super::style::NodeStyle> {
        self.styles.as_deref().and_then(StyleRequest::root)
    }

    /// Whether node `n`, which means `v`, already is written as the edit in
    /// progress asks (true when it asks for nothing). O(`n`) at most.
    pub(super) fn written_as_requested(&self, n: TreeNode<'_>, v: &Value) -> bool {
        let Some(request) = self.styles.as_deref() else {
            return true;
        };
        let Ok(render) = self.render(None, false, false) else {
            // The rewrite reports what is wrong.
            return false;
        };
        request.rules().iter().all(|(path, style)| {
            let (Some(node), Some(value)) =
                (node_at(NodeRef::new(self, n), path), value_at(v, path))
            else {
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
                    let flow = in_flow || *style == super::super::style::NodeStyle::Flow;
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
fn node_at<'d>(node: NodeRef<'d>, path: &Path) -> Option<NodeRef<'d>> {
    use oneyaml_core::PathSegment;
    path.segments()
        .iter()
        .try_fold(node, |n, segment| match segment {
            PathSegment::Index(i) => match n.as_mapping() {
                Some(m) => m.get(Value::from(u64::try_from(*i).ok()?)),
                None => n.get_index(*i),
            },
            PathSegment::Key(k) => n.get(k.as_str()).or_else(|| n.get(&typed_key(k)?)),
            _ => None,
        })
}
