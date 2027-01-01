#![allow(dead_code)]

use std::collections::HashMap;
use std::fmt;

use super::expr::{Expr, TemplateSegment, TemplateString};
use super::value::Value;

const NS_CLASS: &str = "urn:shellie:class";
const NS_ON: &str = "urn:shellie:on";
const NS_XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
const MAX_COMPONENT_DEPTH: usize = 16;
pub const MAX_TAG_DEPTH: usize = 32;

/// Known lowercase built-in primitive tags in the `shellie` v0.6 DSL.
const PRIMITIVE_TAGS: &[&str] = &[
    "window",
    "box",
    "centerbox",
    "overlay",
    "scroll",
    "grid",
    "stack",
    "anim",
    "indicator",
    "label",
    "icon",
    "image",
    "button",
    "slider",
    "switch",
    "entry",
    "progress",
    "linechart",
    "separator",
    "list",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePos {
    pub file: String,
    pub line: usize,
    pub col: usize,
}

impl SourcePos {
    pub fn new(file: impl Into<String>, line: usize, col: usize) -> Self {
        Self {
            file: file.into(),
            line: line.max(1),
            col: col.max(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateError {
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub message: String,
}

impl TemplateError {
    pub fn at(pos: &SourcePos, message: impl Into<String>) -> Self {
        Self {
            file: pos.file.clone(),
            line: pos.line,
            col: pos.col,
            message: message.into(),
        }
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}",
            self.file, self.line, self.col, self.message
        )
    }
}

impl std::error::Error for TemplateError {}

/// Attribute value parsed at template load time (either pure static text or an interpolated
/// `{{ ... }}` template expression).
#[derive(Debug, Clone, PartialEq)]
pub enum AttrValue {
    Static(String),
    Template(TemplateString),
}

impl AttrValue {
    pub fn parse(raw: &str, pos: &SourcePos, attr_name: &str) -> Result<Self, TemplateError> {
        if raw.contains("{{") {
            let tpl = TemplateString::parse(raw).map_err(|err| {
                TemplateError::at(pos, format!("atribut '{attr_name}' tidak valid: {err}"))
            })?;
            if tpl.is_static() {
                let s = tpl
                    .segments
                    .into_iter()
                    .filter_map(|seg| match seg {
                        TemplateSegment::Literal(l) => Some(l),
                        TemplateSegment::Expr(_) => None,
                    })
                    .collect();
                Ok(Self::Static(s))
            } else {
                Ok(Self::Template(tpl))
            }
        } else {
            Ok(Self::Static(raw.to_owned()))
        }
    }

    pub fn as_static(&self) -> Option<&str> {
        match self {
            Self::Static(s) => Some(s.as_str()),
            Self::Template(_) => None,
        }
    }

    pub fn substitute(&self, props: &HashMap<String, Expr>) -> Self {
        match self {
            Self::Static(s) => Self::Static(s.clone()),
            Self::Template(tpl) => {
                let sub = tpl.substitute(props);
                if sub.is_static() {
                    let text = sub
                        .segments
                        .into_iter()
                        .filter_map(|seg| match seg {
                            TemplateSegment::Literal(l) => Some(l),
                            TemplateSegment::Expr(_) => None,
                        })
                        .collect();
                    Self::Static(text)
                } else {
                    Self::Template(sub)
                }
            }
        }
    }

    /// Converts an attribute value passed to a `<component>` into a substitutable [`Expr`].
    pub fn to_prop_expr(&self) -> Expr {
        match self {
            Self::Static(s) => Expr::Literal(Value::String(s.clone())),
            Self::Template(tpl) => tpl.clone().into_expr(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropDef {
    pub name: String,
    pub default: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ComponentDef {
    pub name: String,
    pub props: Vec<PropDef>,
    pub body: Vec<TemplateNode>,
    pub pos: SourcePos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    Text,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    Exec {
        cmd: String,
        interval_ms: u64,
        allow_high_freq: bool,
    },
    ExecStream {
        cmd: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDef {
    pub name: String,
    pub kind: SourceKind,
    pub format: SourceFormat,
    pub timeout_ms: u64,
    pub owner_overlay: Option<String>,
    pub pos: SourcePos,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ElementNode {
    pub tag: String,
    pub attrs: Vec<(String, AttrValue)>,
    pub class_bindings: Vec<(String, Expr)>,
    pub events: Vec<(String, Expr)>,
    pub if_expr: Option<Expr>,
    pub slot_attr: Option<String>,
    pub children: Vec<TemplateNode>,
    pub pos: SourcePos,
}

impl ElementNode {
    pub fn attr(&self, name: &str) -> Option<&AttrValue> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    pub fn static_attr(&self, name: &str) -> Option<&str> {
        self.attr(name).and_then(AttrValue::as_static)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TemplateNode {
    Element(ElementNode),
    If {
        test: Expr,
        children: Vec<TemplateNode>,
        pos: SourcePos,
    },
    For {
        item_var: String,
        list_expr: Expr,
        key_expr: Option<Expr>,
        children: Vec<TemplateNode>,
        pos: SourcePos,
    },
    List {
        item_var: String,
        list_expr: Expr,
        key_expr: Option<Expr>,
        item_height: Option<i32>,
        children: Vec<TemplateNode>,
        pos: SourcePos,
    },
    State {
        name: String,
        default_expr: String,
        persist: bool,
        pos: SourcePos,
    },
    Bind {
        key: String,
        action: String,
        pos: SourcePos,
    },
    Slot {
        name: Option<String>,
        pos: SourcePos,
    },
    Source(SourceDef),
}

/// Parsed content of a single `.xml` file (may contain `<component>`, `<source>`, and/or
/// `<window>` / widget nodes).
#[derive(Debug, Clone, Default)]
pub struct ParsedFile {
    pub components: Vec<ComponentDef>,
    pub nodes: Vec<TemplateNode>,
}

/// Registry of reusable PascalCase `<component>` definitions.
#[derive(Debug, Clone, Default)]
pub struct ComponentRegistry {
    defs: HashMap<String, ComponentDef>,
}

impl ComponentRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, def: ComponentDef) {
        self.defs.insert(def.name.clone(), def);
    }

    pub fn get(&self, name: &str) -> Option<&ComponentDef> {
        self.defs.get(name)
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }
}

/// Parses an XML template file using zero-copy `roxmltree`, injecting implicit `class:` and
/// `on:` namespaces while preserving exact 1-based user line and column numbers for errors.
pub fn parse_file(file_label: &str, source: &str) -> Result<ParsedFile, TemplateError> {
    let wrapped = wrap_with_implicit_namespaces(source);
    let doc = roxmltree::Document::parse(&wrapped).map_err(|err| {
        let pos = err.pos();
        TemplateError {
            file: file_label.to_owned(),
            line: (pos.row as usize).saturating_sub(1).max(1),
            col: pos.col as usize,
            message: format!("XML tidak valid: {err}"),
        }
    })?;

    let root = doc.root_element();
    let mut parsed = ParsedFile::default();

    for child in root.children() {
        if !child.is_element() {
            continue;
        }
        let tag = child.tag_name().name();
        if tag == "component" {
            parsed
                .components
                .push(parse_component(&doc, child, file_label)?);
        } else {
            parsed.nodes.push(parse_node(&doc, child, file_label, 1)?);
        }
    }

    Ok(parsed)
}

/// Expands all `<ComponentName ...>` invocations and `<slot />` placeholders recursively,
/// rejecting cycles (`A -> B -> A`) and nesting deeper than [`MAX_TAG_DEPTH`].
pub fn expand_nodes(
    nodes: &[TemplateNode],
    registry: &ComponentRegistry,
) -> Result<Vec<TemplateNode>, TemplateError> {
    let mut out = Vec::with_capacity(nodes.len());
    let mut active_stack = Vec::new();
    for node in nodes {
        expand_one(
            node,
            registry,
            &HashMap::new(),
            None,
            0,
            0,
            &mut active_stack,
            &mut out,
        )?;
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn expand_one(
    node: &TemplateNode,
    registry: &ComponentRegistry,
    props: &HashMap<String, Expr>,
    slot_children: Option<&[TemplateNode]>,
    comp_depth: usize,
    tag_depth: usize,
    active_stack: &mut Vec<String>,
    out: &mut Vec<TemplateNode>,
) -> Result<(), TemplateError> {
    if tag_depth > MAX_TAG_DEPTH {
        let pos = node_source_pos(node);
        return Err(TemplateError::at(
            pos,
            format!("kedalaman tag melebihi batas maksimum ({MAX_TAG_DEPTH})"),
        ));
    }
    match node {
        TemplateNode::Source(src) => {
            out.push(TemplateNode::Source(src.clone()));
            Ok(())
        }
        TemplateNode::State {
            name,
            default_expr,
            persist,
            pos,
        } => {
            out.push(TemplateNode::State {
                name: name.clone(),
                default_expr: default_expr.clone(),
                persist: *persist,
                pos: pos.clone(),
            });
            Ok(())
        }
        TemplateNode::Bind { key, action, pos } => {
            out.push(TemplateNode::Bind {
                key: key.clone(),
                action: action.clone(),
                pos: pos.clone(),
            });
            Ok(())
        }
        TemplateNode::Slot { pos, .. } => {
            if let Some(children) = slot_children {
                out.extend(children.iter().cloned());
                Ok(())
            } else {
                Err(TemplateError::at(
                    pos,
                    "<slot /> hanya boleh dipakai di dalam <component>",
                ))
            }
        }
        TemplateNode::If {
            test,
            children,
            pos,
        } => {
            let mut expanded_children = Vec::with_capacity(children.len());
            for ch in children {
                expand_one(
                    ch,
                    registry,
                    props,
                    slot_children,
                    comp_depth,
                    tag_depth + 1,
                    active_stack,
                    &mut expanded_children,
                )?;
            }
            out.push(TemplateNode::If {
                test: test.substitute(props),
                children: expanded_children,
                pos: pos.clone(),
            });
            Ok(())
        }
        TemplateNode::For {
            item_var,
            list_expr,
            key_expr,
            children,
            pos,
        } => {
            let mut child_props = props.clone();
            child_props.remove(item_var);
            let mut expanded_children = Vec::with_capacity(children.len());
            for ch in children {
                expand_one(
                    ch,
                    registry,
                    &child_props,
                    slot_children,
                    comp_depth,
                    tag_depth + 1,
                    active_stack,
                    &mut expanded_children,
                )?;
            }
            out.push(TemplateNode::For {
                item_var: item_var.clone(),
                list_expr: list_expr.substitute(props),
                key_expr: key_expr.as_ref().map(|k| k.substitute(&child_props)),
                children: expanded_children,
                pos: pos.clone(),
            });
            Ok(())
        }
        TemplateNode::List {
            item_var,
            list_expr,
            key_expr,
            item_height,
            children,
            pos,
        } => {
            let mut child_props = props.clone();
            child_props.remove(item_var);
            let mut expanded_children = Vec::with_capacity(children.len());
            for ch in children {
                expand_one(
                    ch,
                    registry,
                    &child_props,
                    slot_children,
                    comp_depth,
                    tag_depth + 1,
                    active_stack,
                    &mut expanded_children,
                )?;
            }
            out.push(TemplateNode::List {
                item_var: item_var.clone(),
                list_expr: list_expr.substitute(props),
                key_expr: key_expr.as_ref().map(|k| k.substitute(&child_props)),
                item_height: *item_height,
                children: expanded_children,
                pos: pos.clone(),
            });
            Ok(())
        }
        TemplateNode::Element(el) => {
            let is_component = el.tag.chars().next().is_some_and(char::is_uppercase);
            if is_component {
                if let Some(cycle_start) = active_stack.iter().position(|n| n == &el.tag) {
                    let mut chain: Vec<&str> = active_stack[cycle_start..]
                        .iter()
                        .map(String::as_str)
                        .collect();
                    chain.push(&el.tag);
                    return Err(TemplateError::at(
                        &el.pos,
                        format!("siklus rekursif komponen terdeteksi: {}", chain.join(" -> ")),
                    ));
                }
                if comp_depth >= MAX_COMPONENT_DEPTH {
                    return Err(TemplateError::at(
                        &el.pos,
                        format!(
                            "kedalaman komponen <{}> melebihi batas ({MAX_COMPONENT_DEPTH}); kemungkinan rekursi siklik",
                            el.tag
                        ),
                    ));
                }
                let Some(def) = registry.get(&el.tag) else {
                    return Err(TemplateError::at(
                        &el.pos,
                        format!("komponen <{}> tidak ditemukan di folder components/", el.tag),
                    ));
                };

                let mut caller_slot = Vec::with_capacity(el.children.len());
                for ch in &el.children {
                    expand_one(
                        ch,
                        registry,
                        props,
                        slot_children,
                        comp_depth,
                        tag_depth + 1,
                        active_stack,
                        &mut caller_slot,
                    )?;
                }

                let mut next_props: HashMap<String, Expr> = HashMap::new();
                for p in &def.props {
                    next_props.insert(p.name.clone(), p.default.clone());
                }
                for (attr_name, attr_val) in &el.attrs {
                    let sub_val = attr_val.substitute(props);
                    next_props.insert(attr_name.clone(), sub_val.to_prop_expr());
                }

                active_stack.push(el.tag.clone());
                let start_idx = out.len();
                let mut expand_res = Ok(());
                for body_node in &def.body {
                    if let Err(err) = expand_one(
                        body_node,
                        registry,
                        &next_props,
                        Some(&caller_slot),
                        comp_depth + 1,
                        tag_depth + 1,
                        active_stack,
                        out,
                    ) {
                        expand_res = Err(err);
                        break;
                    }
                }
                active_stack.pop();
                expand_res?;

                if let Some(TemplateNode::Element(root_el)) = out.get_mut(start_idx) {
                    if let Some(ref caller_if) = el.if_expr {
                        let sub_if = caller_if.substitute(props);
                        root_el.if_expr = match root_el.if_expr.take() {
                            Some(existing) => Some(Expr::Binary {
                                op: super::expr::BinaryOp::And,
                                left: Box::new(sub_if),
                                right: Box::new(existing),
                            }),
                            None => Some(sub_if),
                        };
                    }
                    if el.slot_attr.is_some() && root_el.slot_attr.is_none() {
                        root_el.slot_attr = el.slot_attr.clone();
                    }
                    for (cls, expr) in &el.class_bindings {
                        root_el
                            .class_bindings
                            .push((cls.clone(), expr.substitute(props)));
                    }
                    for (ev, expr) in &el.events {
                        root_el.events.push((ev.clone(), expr.substitute(props)));
                    }
                }
                Ok(())
            } else {
                if !PRIMITIVE_TAGS.contains(&el.tag.as_str()) {
                    return Err(TemplateError::at(
                        &el.pos,
                        format!("elemen <{}> tidak dikenal dalam DSL shellie", el.tag),
                    ));
                }

                let mut expanded_children = Vec::with_capacity(el.children.len());
                for ch in &el.children {
                    expand_one(
                        ch,
                        registry,
                        props,
                        slot_children,
                        comp_depth,
                        tag_depth + 1,
                        active_stack,
                        &mut expanded_children,
                    )?;
                }

                let attrs = el
                    .attrs
                    .iter()
                    .map(|(k, v)| (k.clone(), v.substitute(props)))
                    .collect();
                let class_bindings = el
                    .class_bindings
                    .iter()
                    .map(|(k, e)| (k.clone(), e.substitute(props)))
                    .collect();
                let events = el
                    .events
                    .iter()
                    .map(|(k, e)| (k.clone(), e.substitute(props)))
                    .collect();
                let if_expr = el.if_expr.as_ref().map(|e| e.substitute(props));

                out.push(TemplateNode::Element(ElementNode {
                    tag: el.tag.clone(),
                    attrs,
                    class_bindings,
                    events,
                    if_expr,
                    slot_attr: el.slot_attr.clone(),
                    children: expanded_children,
                    pos: el.pos.clone(),
                }));
                Ok(())
            }
        }
    }
}

fn node_source_pos(node: &TemplateNode) -> &SourcePos {
    match node {
        TemplateNode::Element(el) => &el.pos,
        TemplateNode::If { pos, .. }
        | TemplateNode::For { pos, .. }
        | TemplateNode::List { pos, .. }
        | TemplateNode::State { pos, .. }
        | TemplateNode::Bind { pos, .. }
        | TemplateNode::Slot { pos, .. } => pos,
        TemplateNode::Source(s) => &s.pos,
    }
}

fn node_pos(doc: &roxmltree::Document<'_>, node: roxmltree::Node<'_, '_>, file: &str) -> SourcePos {
    let p = doc.text_pos_at(node.range().start);
    SourcePos::new(file, (p.row as usize).saturating_sub(1).max(1), p.col as usize)
}

fn parse_component(
    doc: &roxmltree::Document<'_>,
    node: roxmltree::Node<'_, '_>,
    file: &str,
) -> Result<ComponentDef, TemplateError> {
    let pos = node_pos(doc, node, file);
    let name = node
        .attribute("name")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| TemplateError::at(&pos, "<component> wajib memiliki atribut 'name'"))?
        .to_owned();

    if !name.chars().next().is_some_and(char::is_uppercase) {
        return Err(TemplateError::at(
            &pos,
            format!("nama <component name=\"{name}\"> wajib diawali huruf kapital (PascalCase)"),
        ));
    }

    let props = match node.attribute("props") {
        Some(raw) => parse_props_list(raw, &pos)?,
        None => Vec::new(),
    };

    let mut body = Vec::new();
    for ch in node.children() {
        if ch.is_element() {
            body.push(parse_node(doc, ch, file, 1)?);
        }
    }

    if body.is_empty() {
        return Err(TemplateError::at(
            &pos,
            format!("<component name=\"{name}\"> tidak boleh kosong"),
        ));
    }

    Ok(ComponentDef {
        name,
        props,
        body,
        pos,
    })
}

/// Parses `props="title, subtitle='', accent='subtle'"` into typed [`PropDef`] entries.
fn parse_props_list(raw: &str, pos: &SourcePos) -> Result<Vec<PropDef>, TemplateError> {
    let mut props = Vec::new();
    let mut current = String::new();
    let mut in_quote: Option<char> = None;
    let mut paren_depth = 0usize;

    let flush = |chunk: &str, out: &mut Vec<PropDef>| -> Result<(), TemplateError> {
        let trimmed = chunk.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        if let Some((name, default_src)) = trimmed.split_once('=') {
            let name = name.trim();
            if !is_valid_ident(name) {
                return Err(TemplateError::at(
                    pos,
                    format!("nama prop tidak valid: '{name}'"),
                ));
            }
            let default = Expr::parse(default_src.trim()).map_err(|err| {
                TemplateError::at(
                    pos,
                    format!("nilai default prop '{name}' tidak valid: {err}"),
                )
            })?;
            out.push(PropDef {
                name: name.to_owned(),
                default,
            });
        } else {
            if !is_valid_ident(trimmed) {
                return Err(TemplateError::at(
                    pos,
                    format!("nama prop tidak valid: '{trimmed}'"),
                ));
            }
            out.push(PropDef {
                name: trimmed.to_owned(),
                default: Expr::Literal(Value::String(String::new())),
            });
        }
        Ok(())
    };

    for ch in raw.chars() {
        match in_quote {
            Some(q) => {
                current.push(ch);
                if ch == q {
                    in_quote = None;
                }
            }
            None => match ch {
                '\'' | '"' => {
                    in_quote = Some(ch);
                    current.push(ch);
                }
                '(' => {
                    paren_depth += 1;
                    current.push(ch);
                }
                ')' => {
                    paren_depth = paren_depth.saturating_sub(1);
                    current.push(ch);
                }
                ',' if paren_depth == 0 => {
                    flush(&current, &mut props)?;
                    current.clear();
                }
                _ => current.push(ch),
            },
        }
    }
    flush(&current, &mut props)?;
    Ok(props)
}

fn parse_node(
    doc: &roxmltree::Document<'_>,
    node: roxmltree::Node<'_, '_>,
    file: &str,
    depth: usize,
) -> Result<TemplateNode, TemplateError> {
    let pos = node_pos(doc, node, file);
    if depth > MAX_TAG_DEPTH {
        return Err(TemplateError::at(
            &pos,
            format!("kedalaman tag melebihi batas maksimum ({MAX_TAG_DEPTH})"),
        ));
    }
    let tag = node.tag_name().name();

    match tag {
        "if" => {
            let test_raw = node
                .attribute("test")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| TemplateError::at(&pos, "<if> wajib memiliki atribut 'test'"))?;
            let test = Expr::parse(test_raw).map_err(|err| {
                TemplateError::at(&pos, format!("ekspresi <if test=\"...\"> tidak valid: {err}"))
            })?;
            let mut children = Vec::new();
            for ch in node.children() {
                if ch.is_element() {
                    children.push(parse_node(doc, ch, file, depth + 1)?);
                }
            }
            Ok(TemplateNode::If {
                test,
                children,
                pos,
            })
        }
        "for" | "list" => {
            let each_raw = node
                .attribute("each")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    TemplateError::at(
                        &pos,
                        format!("<{tag}> wajib memiliki atribut each=\"item in list\""),
                    )
                })?;
            let (item_var, list_src) = each_raw.split_once(" in ").ok_or_else(|| {
                TemplateError::at(
                    &pos,
                    format!("format each=\"{each_raw}\" tidak valid (gunakan \"item in list\")"),
                )
            })?;
            let item_var = item_var.trim();
            if !is_valid_ident(item_var) {
                return Err(TemplateError::at(
                    &pos,
                    format!("nama variabel loop '{item_var}' tidak valid"),
                ));
            }
            let list_expr = Expr::parse(list_src.trim()).map_err(|err| {
                TemplateError::at(
                    &pos,
                    format!("ekspresi list pada <{tag}> tidak valid: {err}"),
                )
            })?;
            let key_expr = match node.attribute("key").map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => Some(Expr::parse(raw).map_err(|err| {
                    TemplateError::at(
                        &pos,
                        format!("ekspresi key pada <{tag}> tidak valid: {err}"),
                    )
                })?),
                None => None,
            };
            let mut children = Vec::new();
            for ch in node.children() {
                if ch.is_element() {
                    children.push(parse_node(doc, ch, file, depth + 1)?);
                }
            }
            if tag == "list" {
                let item_height = node
                    .attribute("item-height")
                    .and_then(|s| s.trim().parse::<i32>().ok())
                    .map(|h| h.clamp(16, 480));
                Ok(TemplateNode::List {
                    item_var: item_var.to_owned(),
                    list_expr,
                    key_expr,
                    item_height,
                    children,
                    pos,
                })
            } else {
                Ok(TemplateNode::For {
                    item_var: item_var.to_owned(),
                    list_expr,
                    key_expr,
                    children,
                    pos,
                })
            }
        }
        "state" => {
            let name = node
                .attribute("name")
                .map(str::trim)
                .filter(|s| is_valid_ident(s))
                .ok_or_else(|| {
                    TemplateError::at(&pos, "<state> wajib memiliki atribut 'name' yang valid")
                })?
                .to_owned();
            let default_expr = node
                .attribute("default")
                .map(str::trim)
                .unwrap_or("''")
                .to_owned();
            let persist = matches!(
                node.attribute("persist").map(str::trim),
                Some("true" | "1" | "yes")
            );
            Ok(TemplateNode::State {
                name,
                default_expr,
                persist,
                pos,
            })
        }
        "bind" => {
            let key = node
                .attribute("key")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| TemplateError::at(&pos, "<bind> wajib memiliki atribut 'key'"))?
                .to_owned();
            let action = node
                .attribute("action")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| TemplateError::at(&pos, "<bind> wajib memiliki atribut 'action'"))?
                .to_owned();
            Ok(TemplateNode::Bind { key, action, pos })
        }
        "slot" => Ok(TemplateNode::Slot {
            name: node.attribute("name").map(str::to_owned),
            pos,
        }),
        "source" => Ok(TemplateNode::Source(parse_source(node, pos)?)),
        "component" => Err(TemplateError::at(
            &pos,
            "<component> hanya boleh berada di level atas file XML",
        )),
        _ => {
            let mut attrs = Vec::new();
            let mut class_bindings = Vec::new();
            let mut events = Vec::new();
            let mut if_expr = None;
            let mut slot_attr = None;

            for attr in node.attributes() {
                let name = attr.name();
                let val = attr.value();
                match attr.namespace() {
                    Some(NS_CLASS) => {
                        let expr = Expr::parse(val.trim()).map_err(|err| {
                            TemplateError::at(
                                &pos,
                                format!("ekspresi class:{name} tidak valid: {err}"),
                            )
                        })?;
                        class_bindings.push((name.to_owned(), expr));
                    }
                    Some(NS_ON) => {
                        let expr = Expr::parse(val.trim()).map_err(|err| {
                            TemplateError::at(
                                &pos,
                                format!("ekspresi on:{name} tidak valid: {err}"),
                            )
                        })?;
                        events.push((name.to_owned(), expr));
                    }
                    Some(NS_XSI) => {
                        // Ignore XML Schema hints (`xsi:noNamespaceSchemaLocation`) at runtime.
                    }
                    Some(other_ns) => {
                        return Err(TemplateError::at(
                            &pos,
                            format!("namespace atribut tidak didukung: '{other_ns}:{name}'"),
                        ));
                    }
                    None => match name {
                        "if" => {
                            if_expr = Some(Expr::parse(val.trim()).map_err(|err| {
                                TemplateError::at(&pos, format!("ekspresi if tidak valid: {err}"))
                            })?);
                        }
                        "slot" => {
                            slot_attr = Some(val.trim().to_owned());
                        }
                        _ => {
                            attrs.push((name.to_owned(), AttrValue::parse(val, &pos, name)?));
                        }
                    },
                }
            }

            let mut children = Vec::new();
            for ch in node.children() {
                if ch.is_element() {
                    children.push(parse_node(doc, ch, file, depth + 1)?);
                }
            }

            Ok(TemplateNode::Element(ElementNode {
                tag: tag.to_owned(),
                attrs,
                class_bindings,
                events,
                if_expr,
                slot_attr,
                children,
                pos,
            }))
        }
    }
}

fn parse_source(
    node: roxmltree::Node<'_, '_>,
    pos: SourcePos,
) -> Result<SourceDef, TemplateError> {
    let name = node
        .attribute("name")
        .map(str::trim)
        .filter(|s| is_valid_ident(s))
        .ok_or_else(|| {
            TemplateError::at(&pos, "<source> wajib memiliki atribut 'name' yang valid")
        })?
        .to_owned();

    let format = match node
        .attribute("format")
        .map(str::trim)
        .unwrap_or("text")
        .to_lowercase()
        .as_str()
    {
        "text" | "" => SourceFormat::Text,
        "json" => SourceFormat::Json,
        other => {
            return Err(TemplateError::at(
                &pos,
                format!("format <source> tidak dikenal '{other}' (gunakan 'text' atau 'json')"),
            ));
        }
    };

    let exec_stream = node
        .attribute("exec-stream")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let exec_once = node
        .attribute("exec")
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let allow_high_freq = matches!(
        node.attribute("allow-high-freq").map(str::trim),
        Some("true" | "1" | "yes")
    );
    let timeout_ms = match node.attribute("timeout") {
        Some(raw) if !raw.trim().is_empty() => {
            let parsed = parse_duration_ms(raw, &pos)?;
            let min_ms = if allow_high_freq { 100 } else { 1000 };
            parsed.clamp(min_ms, 60_000)
        }
        _ => 5000,
    };

    let kind = match (exec_stream, exec_once) {
        (Some(cmd), None) => SourceKind::ExecStream {
            cmd: cmd.to_owned(),
        },
        (None, Some(cmd)) => {
            let interval_raw = node.attribute("interval").unwrap_or("60s");
            let parsed_ms = parse_duration_ms(interval_raw, &pos)?;
            let interval_ms = if allow_high_freq {
                parsed_ms.max(100)
            } else {
                if parsed_ms < 1000 {
                    eprintln!(
                        "shellie: peringatan {pos}: <source name=\"{name}\"> interval {interval_raw} di-clamp ke 1s (tambahkan allow-high-freq=\"true\" bila memang perlu)"
                    );
                }
                parsed_ms.max(1000)
            };
            SourceKind::Exec {
                cmd: cmd.to_owned(),
                interval_ms,
                allow_high_freq,
            }
        }
        (Some(_), Some(_)) => {
            return Err(TemplateError::at(
                &pos,
                "<source> tidak boleh memakai 'exec' dan 'exec-stream' sekaligus",
            ));
        }
        (None, None) => {
            return Err(TemplateError::at(
                &pos,
                "<source> wajib memiliki atribut 'exec' atau 'exec-stream'",
            ));
        }
    };

    Ok(SourceDef {
        name,
        kind,
        format,
        timeout_ms,
        owner_overlay: None,
        pos,
    })
}

impl fmt::Display for SourcePos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.col)
    }
}

pub fn parse_duration_secs(raw: &str, pos: &SourcePos) -> Result<u64, TemplateError> {
    Ok((parse_duration_ms(raw, pos)? / 1000).max(1))
}

pub fn parse_duration_ms(raw: &str, pos: &SourcePos) -> Result<u64, TemplateError> {
    let s = raw.trim().to_lowercase();
    if let Some(v) = s.strip_suffix("ms") {
        let ms: u64 = v
            .trim()
            .parse()
            .map_err(|_| TemplateError::at(pos, format!("durasi tidak valid: '{raw}'")))?;
        Ok(ms.max(1))
    } else if let Some(v) = s.strip_suffix('h') {
        let h: u64 = v
            .trim()
            .parse()
            .map_err(|_| TemplateError::at(pos, format!("durasi tidak valid: '{raw}'")))?;
        Ok(h.saturating_mul(3_600_000).max(1000))
    } else if let Some(v) = s.strip_suffix('m') {
        let m: u64 = v
            .trim()
            .parse()
            .map_err(|_| TemplateError::at(pos, format!("durasi tidak valid: '{raw}'")))?;
        Ok(m.saturating_mul(60_000).max(1000))
    } else if let Some(v) = s.strip_suffix('s') {
        let secs: u64 = v
            .trim()
            .parse()
            .map_err(|_| TemplateError::at(pos, format!("durasi tidak valid: '{raw}'")))?;
        Ok(secs.saturating_mul(1000).max(1000))
    } else {
        let secs: u64 = s
            .parse()
            .map_err(|_| TemplateError::at(pos, format!("durasi tidak valid: '{raw}'")))?;
        Ok(secs.saturating_mul(1000).max(1000))
    }
}

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Wraps raw XML inside a 1-line root element declaring `xmlns:class` and `xmlns:on` so
/// `class:*`, `on:*`, and multi-root `<source>` + `<window>` files parse cleanly while
/// preserving exact user line numbers (`row - 1`) and column numbers.
fn wrap_with_implicit_namespaces(source: &str) -> String {
    let cleaned = strip_xml_prolog_preserving_lines(source);
    let mut out = String::with_capacity(cleaned.len() + 96);
    out.push_str("<shellie-root xmlns:class=\"");
    out.push_str(NS_CLASS);
    out.push_str("\" xmlns:on=\"");
    out.push_str(NS_ON);
    out.push_str("\">\n");
    out.push_str(&cleaned);
    out.push_str("\n</shellie-root>");
    out
}

fn strip_xml_prolog_preserving_lines(source: &str) -> String {
    let trimmed_start = source.trim_start();
    if let Some(after_start) = trimmed_start.strip_prefix("<?xml")
        && let Some(end_rel) = after_start.find("?>")
    {
        let leading_ws_len = source.len() - trimmed_start.len();
        let prolog_end = leading_ws_len + 5 + end_rel + 2;
        let mut out = String::with_capacity(source.len());
        for ch in source[..prolog_end].chars() {
            out.push(if ch == '\n' { '\n' } else { ' ' });
        }
        out.push_str(&source[prolog_end..]);
        return out;
    }
    source.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::expr::EvalScope;
    use crate::engine::state_bus::StateBus;

    #[test]
    fn parses_and_expands_bento_card_and_mini_media_examples() {
        let bento_src = include_str!("../../docs/archive/v2/examples/widgets/BentoCard.xml");
        let mini_src = include_str!("../../docs/archive/v2/examples/widgets/mini-media.xml");

        let bento_file = parse_file("BentoCard.xml", bento_src).expect("parse BentoCard.xml");
        assert_eq!(bento_file.components.len(), 1);
        assert_eq!(bento_file.components[0].name, "BentoCard");
        assert_eq!(bento_file.components[0].props.len(), 3);

        let mut reg = ComponentRegistry::new();
        for comp in bento_file.components {
            reg.register(comp);
        }

        let mini_file = parse_file("mini-media.xml", mini_src).expect("parse mini-media.xml");
        let expanded = expand_nodes(&mini_file.nodes, &reg).expect("expand mini-media.xml");
        assert_eq!(expanded.len(), 1);

        // Root is <window name="shellie-mini-media"> containing the expanded <box class="bento-card accent-sky">
        let TemplateNode::Element(win) = &expanded[0] else {
            panic!("expected window element");
        };
        assert_eq!(win.tag, "window");
        assert_eq!(win.static_attr("name"), Some("ashell-mini-media"));

        let TemplateNode::Element(card) = &win.children[0] else {
            panic!("expected expanded BentoCard box");
        };
        assert_eq!(card.tag, "box");
        // Static prop `accent="sky"` folded directly into Static("bento-card accent-sky")!
        assert_eq!(card.static_attr("class"), Some("bento-card accent-sky"));

        // Verify header title & subtitle reactive bindings were substituted accurately.
        let TemplateNode::Element(header) = &card.children[0] else {
            panic!("expected header box");
        };
        let TemplateNode::Element(title_lbl) = &header.children[0] else {
            panic!("expected title label");
        };
        let TemplateNode::Element(sub_lbl) = &header.children[1] else {
            panic!("expected subtitle label");
        };

        let bus = StateBus::new();
        bus.set("media.title", "Bohemian Rhapsody Remastered 2011");
        bus.set("media.artist", "Queen");
        let scope = EvalScope::empty();

        let AttrValue::Template(title_tpl) = title_lbl.attr("text").unwrap() else {
            panic!("title must stay reactive template");
        };
        assert_eq!(
            title_tpl.eval(&bus, &scope).unwrap(),
            "Bohemian Rhapsody Remaste…"
        );
        assert_eq!(
            sub_lbl.if_expr.as_ref().unwrap().eval(&bus, &scope).unwrap(),
            Value::Bool(true)
        );

        // Verify <slot /> was replaced with mini-media's content box (album art + controls).
        let TemplateNode::Element(slot_box) = &card.children[1] else {
            panic!("expected slotted box");
        };
        assert_eq!(slot_box.tag, "box");
        assert_eq!(slot_box.children.len(), 2);
    }

    #[test]
    fn parses_and_expands_declarative_bar_example() {
        let bar_src = include_str!("../../docs/archive/v2/examples/widgets/bar.xml");
        let bar_file = parse_file("bar.xml", bar_src).expect("parse bar.xml");
        let expanded = expand_nodes(&bar_file.nodes, &ComponentRegistry::new())
            .expect("expand bar.xml");
        assert_eq!(expanded.len(), 1);
        let TemplateNode::Element(win) = &expanded[0] else {
            panic!("expected window");
        };
        assert_eq!(win.tag, "window");
        assert_eq!(win.static_attr("anchor"), Some("top left right"));
    }

    #[test]
    fn reports_exact_file_line_and_column_on_xml_or_expr_errors() {
        let bad_xml = "<window name=\"test\">\n  <label text=\"ok\" />\n  <box>\n</window>";
        let err = parse_file("broken.xml", bad_xml).unwrap_err();
        assert_eq!(err.file, "broken.xml");
        assert_eq!(err.line, 4);
        assert!(err.to_string().starts_with("broken.xml:4:"));

        let bad_expr = "<window name=\"test\">\n  <button on:click=\"audio.step(\" />\n</window>";
        let err = parse_file("bad_expr.xml", bad_expr).unwrap_err();
        assert_eq!(err.file, "bad_expr.xml");
        assert_eq!(err.line, 2);

        // Indirect cyclic component reference A -> B -> A must error cleanly with cycle path.
        let cycle = "<component name=\"Alpha\"><Beta /></component><component name=\"Beta\"><Alpha /></component><Alpha />";
        let pf = parse_file("cycle.xml", cycle).unwrap();
        let mut reg = ComponentRegistry::new();
        for c in pf.components {
            reg.register(c);
        }
        let err = expand_nodes(&pf.nodes, &reg).unwrap_err();
        assert!(err.message.contains("Alpha -> Beta -> Alpha"), "msg={}", err.message);

        // Excessively nested tags (> 32) must be rejected.
        let deep = format!("{}<label text=\"x\" />{}", "<box>".repeat(34), "</box>".repeat(34));
        assert!(parse_file("deep.xml", &deep).is_err());
    }

    #[test]
    fn clamps_source_interval_unless_allow_high_freq() {
        let clamped_xml = r#"<source name="fast" exec="echo 1" interval="200ms" />"#;
        let pf = parse_file("src.xml", clamped_xml).unwrap();
        let TemplateNode::Source(s) = &pf.nodes[0] else {
            panic!("expected source");
        };
        assert_eq!(
            s.kind,
            SourceKind::Exec {
                cmd: "echo 1".to_owned(),
                interval_ms: 1000,
                allow_high_freq: false,
            }
        );

        let allowed_xml = r#"<source name="fast" exec="echo 1" interval="250ms" allow-high-freq="true" />"#;
        let pf2 = parse_file("src2.xml", allowed_xml).unwrap();
        let TemplateNode::Source(s2) = &pf2.nodes[0] else {
            panic!("expected source");
        };
        assert_eq!(
            s2.kind,
            SourceKind::Exec {
                cmd: "echo 1".to_owned(),
                interval_ms: 250,
                allow_high_freq: true,
            }
        );
    }

    #[test]
    fn parses_multi_root_source_and_window_in_same_file() {
        let src = r#"
<source name="updates" exec="checkupdates | wc -l" interval="1800s" format="text" />
<source name="pomodoro" exec-stream="~/.config/shellie/scripts/pomodoro.sh" format="json" />
<window name="updates-pill" layer="top" anchor="top right">
  <button if="source.updates != '0'" on:click="shell.spawn('alacritty')">
    <label text="{{ source.updates }}" />
  </button>
</window>
"#;
        let pf = parse_file("updates.xml", src).expect("parse multi-root");
        assert_eq!(pf.nodes.len(), 3);
        assert!(matches!(pf.nodes[0], TemplateNode::Source(_)));
        assert!(matches!(pf.nodes[1], TemplateNode::Source(_)));
        assert!(matches!(pf.nodes[2], TemplateNode::Element(_)));
    }

    #[test]
    fn parses_durations_in_ms_s_m_h_and_source_timeout() {
        let pos = SourcePos::new("t.xml", 1, 1);
        assert_eq!(parse_duration_ms("500ms", &pos).unwrap(), 500);
        assert_eq!(parse_duration_ms("5s", &pos).unwrap(), 5_000);
        assert_eq!(parse_duration_ms("15m", &pos).unwrap(), 900_000);
        assert_eq!(parse_duration_ms("1h", &pos).unwrap(), 3_600_000);
        assert_eq!(parse_duration_ms("12", &pos).unwrap(), 12_000);
        assert_eq!(parse_duration_ms("0ms", &pos).unwrap(), 1);
        assert!(parse_duration_ms("abc", &pos).is_err());

        let xml = r#"<window name="w">
  <source name="weather" exec="echo hi" interval="15m" timeout="10s" format="json" />
  <source name="fast" exec="echo fast" interval="2s" timeout="500ms" allow-high-freq="true" />
</window>"#;
        let parsed = parse_file("src.xml", xml).unwrap();
        let mut sources = Vec::new();
        for node in &parsed.nodes {
            if let TemplateNode::Element(win) = node {
                for ch in &win.children {
                    if let TemplateNode::Source(s) = ch {
                        sources.push(s);
                    }
                }
            }
        }
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].timeout_ms, 10_000);
        assert!(matches!(
            sources[0].kind,
            SourceKind::Exec { interval_ms: 900_000, allow_high_freq: false, .. }
        ));
        assert_eq!(sources[1].timeout_ms, 500);
        assert!(matches!(
            sources[1].kind,
            SourceKind::Exec { interval_ms: 2_000, allow_high_freq: true, .. }
        ));
    }
}
