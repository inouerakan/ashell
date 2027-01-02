#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use super::state_bus::StateBus;
use super::value::Value;

/// Per-window scalar state backend backing `state.<name>`, `state.set(...)`, and `state.toggle(...)`
/// without polluting the global [`StateBus`].
pub trait LocalStateBackend {
    fn get(&self, name: &str) -> Value;
    fn set(&self, name: &str, value: Value) -> Result<(), String>;
    fn toggle(&self, name: &str) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExprError {
    pub message: String,
    pub position: Option<usize>,
}

impl ExprError {
    fn at(position: usize, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            position: Some(position),
        }
    }

    fn runtime(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            position: None,
        }
    }
}

impl fmt::Display for ExprError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.position {
            Some(pos) => write!(f, "expression error di kolom {}: {}", pos + 1, self.message),
            None => write!(f, "expression error: {}", self.message),
        }
    }
}

impl std::error::Error for ExprError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
    Neg,
    Pos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PipeCall {
    pub name: String,
    pub args: Vec<Expr>,
}

/// Pure-Rust expression AST for `{{ ... }}`, `if="..."`, `class:x="..."`, and `on:*="..."`.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Literal(Value),
    /// Dotted signal/variable path such as `audio.volume` or `ws.is_focused`.
    Path(String),
    /// Local event value `$value` (optionally with nested fields like `$value.id`).
    EventValue(Vec<String>),
    /// Per-monitor output identifier `$output` (defaults to `""` until multi-output binding lands).
    Output,
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_branch: Box<Expr>,
        else_branch: Box<Expr>,
    },
    Pipe {
        input: Box<Expr>,
        pipe: PipeCall,
    },
    Call {
        name: String,
        args: Vec<Expr>,
    },
}

/// Local variable scope passed during evaluation (e.g. `<for each="ws in ...">` items,
/// `<component>` props, `$output`, `<state>`, and `$value` for `on:change` / `on:submit`).
#[derive(Clone, Default)]
pub struct EvalScope {
    locals: HashMap<String, Value>,
    event_value: Option<Value>,
    local_state: Option<Rc<dyn LocalStateBackend>>,
}

impl fmt::Debug for EvalScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EvalScope")
            .field("locals", &self.locals)
            .field("event_value", &self.event_value)
            .field("has_local_state", &self.local_state.is_some())
            .finish()
    }
}

impl EvalScope {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn with_event_value(mut self, val: impl Into<Value>) -> Self {
        self.event_value = Some(val.into());
        self
    }

    pub fn with_local(mut self, name: impl Into<String>, val: impl Into<Value>) -> Self {
        self.locals.insert(name.into(), val.into());
        self
    }

    pub fn with_local_state(mut self, state: Rc<dyn LocalStateBackend>) -> Self {
        self.local_state = Some(state);
        self
    }

    pub fn set_local(&mut self, name: impl Into<String>, val: impl Into<Value>) {
        self.locals.insert(name.into(), val.into());
    }

    pub fn set_event_value(&mut self, val: impl Into<Value>) {
        self.event_value = Some(val.into());
    }

    pub fn set_local_state(&mut self, state: Option<Rc<dyn LocalStateBackend>>) {
        self.local_state = state;
    }

    fn resolve_path(&self, path: &str, bus: &StateBus) -> Value {
        if let Some(state_key) = path.strip_prefix("state.")
            && let Some(ref ls) = self.local_state
        {
            return ls.get(state_key);
        }
        if let Some(v) = self.locals.get(path) {
            return v.clone();
        }
        if let Some((head, rest)) = path.split_once('.')
            && let Some(local_root) = self.locals.get(head)
        {
            return local_root.get_dotted(rest).cloned().unwrap_or(Value::Null);
        }
        bus.get(path)
    }

    fn resolve_event_value(&self, fields: &[String]) -> Value {
        let Some(root) = self.event_value.as_ref() else {
            return Value::Null;
        };
        if fields.is_empty() {
            return root.clone();
        }
        let segs: Vec<&str> = fields.iter().map(String::as_str).collect();
        root.get_path(&segs).cloned().unwrap_or(Value::Null)
    }
}

impl Expr {
    /// Parses a DSL expression string into an AST without panicking on syntax errors.
    pub fn parse(input: &str) -> Result<Self, ExprError> {
        let tokens = tokenize(input)?;
        let mut parser = Parser { tokens, pos: 0 };
        let expr = parser.parse_ternary()?;
        if let Some(tok) = parser.peek() {
            return Err(ExprError::at(
                tok.pos,
                format!("token tak terduga '{}'", tok.kind.describe()),
            ));
        }
        Ok(expr)
    }

    /// Collects all signal keys referenced by this expression so the template compiler can
    /// subscribe with fine-grained precision (ignores action names and `$value`).
    pub fn referenced_keys(&self) -> HashSet<String> {
        let mut out = HashSet::new();
        self.collect_keys(&mut out);
        out
    }

    /// Collects referenced keys while excluding local scope roots (such as loop variable `ws`
    /// inside `<for each="ws in niri.workspaces">`).
    pub fn referenced_keys_excluding(&self, local_roots: &HashSet<&str>) -> HashSet<String> {
        let mut out = HashSet::new();
        self.collect_keys(&mut out);
        out.retain(|k| {
            let root = k.split('.').next().unwrap_or(k.as_str());
            !local_roots.contains(root)
        });
        out
    }

    /// Extracts top-level namespaces (e.g. `"wifi"`, `"audio"`, `"niri"`) referenced by this
    /// expression, ready for Lazy Service Activation.
    pub fn referenced_namespaces(&self) -> HashSet<String> {
        self.referenced_keys()
            .into_iter()
            .filter_map(|k| k.split('.').next().map(str::to_owned))
            .collect()
    }

    /// Collects the first argument representation of any `Call` matching `target_name`
    /// (used by the preset security audit gate for `shell.spawn(...)`).
    pub fn collect_call_args(&self, target_name: &str, out: &mut Vec<String>) {
        match self {
            Self::Literal(_) | Self::Path(_) | Self::EventValue(_) | Self::Output => {}
            Self::Unary { expr, .. } => expr.collect_call_args(target_name, out),
            Self::Binary { left, right, .. } => {
                left.collect_call_args(target_name, out);
                right.collect_call_args(target_name, out);
            }
            Self::Ternary {
                cond,
                then_branch,
                else_branch,
            } => {
                cond.collect_call_args(target_name, out);
                then_branch.collect_call_args(target_name, out);
                else_branch.collect_call_args(target_name, out);
            }
            Self::Pipe { input, pipe } => {
                input.collect_call_args(target_name, out);
                for arg in &pipe.args {
                    arg.collect_call_args(target_name, out);
                }
            }
            Self::Call { name, args } => {
                if name == target_name {
                    let preview = match args.first() {
                        Some(Self::Literal(val)) => val.to_display_string(),
                        Some(other) => format!("{other:?}"),
                        None => String::new(),
                    };
                    out.push(preview);
                }
                for arg in args {
                    arg.collect_call_args(target_name, out);
                }
            }
        }
    }

    /// Collects action namespaces invoked via `namespace.action(...)` inside event handlers.
    pub fn referenced_action_namespaces(&self) -> HashSet<String> {
        let mut out = HashSet::new();
        self.collect_action_namespaces(&mut out);
        out
    }

    fn collect_action_namespaces(&self, out: &mut HashSet<String>) {
        match self {
            Self::Literal(_) | Self::Path(_) | Self::EventValue(_) | Self::Output => {}
            Self::Unary { expr, .. } => expr.collect_action_namespaces(out),
            Self::Binary { left, right, .. } => {
                left.collect_action_namespaces(out);
                right.collect_action_namespaces(out);
            }
            Self::Ternary {
                cond,
                then_branch,
                else_branch,
            } => {
                cond.collect_action_namespaces(out);
                then_branch.collect_action_namespaces(out);
                else_branch.collect_action_namespaces(out);
            }
            Self::Pipe { input, pipe } => {
                input.collect_action_namespaces(out);
                for arg in &pipe.args {
                    arg.collect_action_namespaces(out);
                }
            }
            Self::Call { name, args } => {
                if let Some((ns, _)) = name.split_once('.') {
                    out.insert(ns.to_owned());
                }
                for arg in args {
                    arg.collect_action_namespaces(out);
                }
            }
        }
    }

    /// Substitutes component prop identifiers (`Expr::Path(prop_name)`) with their caller
    /// expressions during `<component>` AST expansion.
    pub fn substitute(&self, props: &HashMap<String, Expr>) -> Expr {
        if props.is_empty() {
            return self.clone();
        }
        match self {
            Self::Literal(_) | Self::EventValue(_) | Self::Output => self.clone(),
            Self::Path(path) => {
                if let Some(replacement) = props.get(path) {
                    return replacement.clone();
                }
                if let Some((head, rest)) = path.split_once('.')
                    && let Some(Expr::Path(base)) = props.get(head)
                {
                    return Expr::Path(format!("{base}.{rest}"));
                }
                self.clone()
            }
            Self::Unary { op, expr } => Self::Unary {
                op: *op,
                expr: Box::new(expr.substitute(props)),
            },
            Self::Binary { op, left, right } => Self::Binary {
                op: *op,
                left: Box::new(left.substitute(props)),
                right: Box::new(right.substitute(props)),
            },
            Self::Ternary {
                cond,
                then_branch,
                else_branch,
            } => Self::Ternary {
                cond: Box::new(cond.substitute(props)),
                then_branch: Box::new(then_branch.substitute(props)),
                else_branch: Box::new(else_branch.substitute(props)),
            },
            Self::Pipe { input, pipe } => Self::Pipe {
                input: Box::new(input.substitute(props)),
                pipe: PipeCall {
                    name: pipe.name.clone(),
                    args: pipe.args.iter().map(|a| a.substitute(props)).collect(),
                },
            },
            Self::Call { name, args } => Self::Call {
                name: name.clone(),
                args: args.iter().map(|a| a.substitute(props)).collect(),
            },
        }
    }

    fn collect_keys(&self, out: &mut HashSet<String>) {
        match self {
            Self::Literal(_) | Self::EventValue(_) | Self::Output => {}
            Self::Path(p) => {
                out.insert(p.clone());
            }
            Self::Unary { expr, .. } => expr.collect_keys(out),
            Self::Binary { left, right, .. } => {
                left.collect_keys(out);
                right.collect_keys(out);
            }
            Self::Ternary {
                cond,
                then_branch,
                else_branch,
            } => {
                cond.collect_keys(out);
                then_branch.collect_keys(out);
                else_branch.collect_keys(out);
            }
            Self::Pipe { input, pipe } => {
                input.collect_keys(out);
                for arg in &pipe.args {
                    arg.collect_keys(out);
                }
            }
            Self::Call { args, .. } => {
                for arg in args {
                    arg.collect_keys(out);
                }
            }
        }
    }

    /// Evaluates a read-only expression (`{{ ... }}`, `if="..."`, `class:x="..."`).
    /// Calling an action from a read-only expression returns an error instead of executing side effects.
    pub fn eval(&self, bus: &StateBus, scope: &EvalScope) -> Result<Value, ExprError> {
        self.eval_internal(bus, scope, false)
    }

    /// Evaluates an event expression (`on:click`, `on:change`, `on:submit`), allowing
    /// action calls (`Expr::Call`) to dispatch into `bus.dispatch(...)`.
    pub fn exec(&self, bus: &StateBus, scope: &EvalScope) -> Result<Value, ExprError> {
        self.eval_internal(bus, scope, true)
    }

    fn eval_internal(
        &self,
        bus: &StateBus,
        scope: &EvalScope,
        allow_actions: bool,
    ) -> Result<Value, ExprError> {
        match self {
            Self::Literal(v) => Ok(v.clone()),
            Self::Path(path) => Ok(scope.resolve_path(path, bus)),
            Self::EventValue(fields) => Ok(scope.resolve_event_value(fields)),
            Self::Output => Ok(scope
                .locals
                .get("$output")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new()))),
            Self::Unary { op, expr } => {
                let val = expr.eval_internal(bus, scope, allow_actions)?;
                eval_unary(*op, val)
            }
            Self::Binary { op, left, right } => match op {
                BinaryOp::And => {
                    let lv = left.eval_internal(bus, scope, allow_actions)?;
                    if !lv.is_truthy() {
                        return Ok(Value::Bool(false));
                    }
                    let rv = right.eval_internal(bus, scope, allow_actions)?;
                    Ok(Value::Bool(rv.is_truthy()))
                }
                BinaryOp::Or => {
                    let lv = left.eval_internal(bus, scope, allow_actions)?;
                    if lv.is_truthy() {
                        return Ok(Value::Bool(true));
                    }
                    let rv = right.eval_internal(bus, scope, allow_actions)?;
                    Ok(Value::Bool(rv.is_truthy()))
                }
                _ => {
                    let lv = left.eval_internal(bus, scope, allow_actions)?;
                    let rv = right.eval_internal(bus, scope, allow_actions)?;
                    eval_binary(*op, lv, rv)
                }
            },
            Self::Ternary {
                cond,
                then_branch,
                else_branch,
            } => {
                if cond.eval_internal(bus, scope, allow_actions)?.is_truthy() {
                    then_branch.eval_internal(bus, scope, allow_actions)
                } else {
                    else_branch.eval_internal(bus, scope, allow_actions)
                }
            }
            Self::Pipe { input, pipe } => {
                let val = input.eval_internal(bus, scope, allow_actions)?;
                let mut args = Vec::with_capacity(pipe.args.len());
                for a in &pipe.args {
                    args.push(a.eval_internal(bus, scope, allow_actions)?);
                }
                apply_pipe(&pipe.name, val, &args)
            }
            Self::Call { name, args } => {
                if !allow_actions {
                    return Err(ExprError::runtime(format!(
                        "action call '{name}(...)' hanya diizinkan pada event handler (on:*)"
                    )));
                }
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(a.eval_internal(bus, scope, false)?);
                }
                if name == "state.set"
                    && let Some(ref ls) = scope.local_state
                {
                    let key = eval_args
                        .first()
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            ExprError::runtime("state.set membutuhkan nama state (string)")
                        })?;
                    let val = eval_args.get(1).cloned().unwrap_or(Value::Null);
                    ls.set(key, val).map_err(ExprError::runtime)?;
                    return Ok(Value::Null);
                }
                if name == "state.toggle"
                    && let Some(ref ls) = scope.local_state
                {
                    let key = eval_args
                        .first()
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            ExprError::runtime("state.toggle membutuhkan nama state (string)")
                        })?;
                    ls.toggle(key).map_err(ExprError::runtime)?;
                    return Ok(Value::Null);
                }
                bus.dispatch(name, &eval_args)
                    .map_err(ExprError::runtime)?;
                Ok(Value::Null)
            }
        }
    }
}

/// Interpolated string attribute containing literal text and `{{ expr }}` segments,
/// e.g. `"bento-card accent-{{ accent }}"` or `"{{ audio.volume | round }}%"`.
#[derive(Debug, Clone, PartialEq)]
pub enum TemplateSegment {
    Literal(String),
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TemplateString {
    pub segments: Vec<TemplateSegment>,
}

impl TemplateString {
    pub fn parse(input: &str) -> Result<Self, ExprError> {
        let mut segments = Vec::new();
        let mut rest = input;
        let mut offset = 0usize;

        while let Some(start) = rest.find("{{") {
            if start > 0 {
                segments.push(TemplateSegment::Literal(rest[..start].to_owned()));
            }
            let after_open = &rest[start + 2..];
            let Some(end) = after_open.find("}}") else {
                return Err(ExprError::at(
                    offset + start,
                    "interpolasi '{{' tidak ditutup dengan '}}'",
                ));
            };
            let expr_src = after_open[..end].trim();
            let expr = Expr::parse(expr_src).map_err(|mut err| {
                if let Some(p) = err.position {
                    err.position = Some(offset + start + 2 + p);
                }
                err
            })?;
            segments.push(TemplateSegment::Expr(expr));
            let consumed = start + 2 + end + 2;
            offset += consumed;
            rest = &rest[consumed..];
        }

        if !rest.is_empty() {
            segments.push(TemplateSegment::Literal(rest.to_owned()));
        }

        Ok(Self { segments })
    }

    pub fn is_static(&self) -> bool {
        self.segments
            .iter()
            .all(|s| matches!(s, TemplateSegment::Literal(_)))
    }

    pub fn referenced_keys(&self) -> HashSet<String> {
        let mut keys = HashSet::new();
        for seg in &self.segments {
            if let TemplateSegment::Expr(expr) = seg {
                expr.collect_keys(&mut keys);
            }
        }
        keys
    }

    pub fn referenced_keys_excluding(&self, local_roots: &HashSet<&str>) -> HashSet<String> {
        let mut keys = self.referenced_keys();
        keys.retain(|k| {
            let root = k.split('.').next().unwrap_or(k.as_str());
            !local_roots.contains(root)
        });
        keys
    }

    /// Substitutes component props inside every `{{ expr }}` segment and collapses
    /// any literal segments together so static props compile to zero subscriptions.
    pub fn substitute(&self, props: &HashMap<String, Expr>) -> Self {
        let mut out: Vec<TemplateSegment> = Vec::with_capacity(self.segments.len());
        for seg in &self.segments {
            match seg {
                TemplateSegment::Literal(lit) => push_literal(&mut out, lit),
                TemplateSegment::Expr(expr) => {
                    let sub = expr.substitute(props);
                    if let Expr::Literal(val) = sub {
                        push_literal(&mut out, &val.to_display_string());
                    } else {
                        out.push(TemplateSegment::Expr(sub));
                    }
                }
            }
        }
        Self { segments: out }
    }

    /// Converts this interpolated template into an equivalent single [`Expr`] so it can be
    /// passed as a `<component>` prop value.
    pub fn into_expr(self) -> Expr {
        let mut iter = self.segments.into_iter().map(|seg| match seg {
            TemplateSegment::Literal(s) => Expr::Literal(Value::String(s)),
            TemplateSegment::Expr(e) => e,
        });
        let Some(first) = iter.next() else {
            return Expr::Literal(Value::String(String::new()));
        };
        iter.fold(first, |acc, next| Expr::Binary {
            op: BinaryOp::Add,
            left: Box::new(acc),
            right: Box::new(next),
        })
    }

    pub fn eval(&self, bus: &StateBus, scope: &EvalScope) -> Result<String, ExprError> {
        let mut out = String::new();
        for seg in &self.segments {
            match seg {
                TemplateSegment::Literal(lit) => out.push_str(lit),
                TemplateSegment::Expr(expr) => {
                    let val = expr.eval(bus, scope)?;
                    out.push_str(&val.to_display_string());
                }
            }
        }
        Ok(out)
    }
}

fn push_literal(out: &mut Vec<TemplateSegment>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(TemplateSegment::Literal(prev)) = out.last_mut() {
        prev.push_str(text);
    } else {
        out.push(TemplateSegment::Literal(text.to_owned()));
    }
}

fn eval_unary(op: UnaryOp, val: Value) -> Result<Value, ExprError> {
    match op {
        UnaryOp::Not => Ok(Value::Bool(!val.is_truthy())),
        UnaryOp::Neg => match val {
            Value::Int(i) => Ok(Value::Int(i.wrapping_neg())),
            Value::Float(f) => Ok(Value::Float(-f)),
            other => match other.as_f64() {
                Some(f) => Ok(Value::Float(-f)),
                None => Err(ExprError::runtime("operator unary '-' membutuhkan angka")),
            },
        },
        UnaryOp::Pos => match val {
            Value::Int(i) => Ok(Value::Int(i)),
            Value::Float(f) => Ok(Value::Float(f)),
            other => match other.as_f64() {
                Some(f) => Ok(Value::Float(f)),
                None => Err(ExprError::runtime("operator unary '+' membutuhkan angka")),
            },
        },
    }
}

fn eval_binary(op: BinaryOp, left: Value, right: Value) -> Result<Value, ExprError> {
    match op {
        BinaryOp::Eq => Ok(Value::Bool(left.expr_eq(&right))),
        BinaryOp::Ne => Ok(Value::Bool(!left.expr_eq(&right))),
        BinaryOp::Lt => Ok(Value::Bool(
            left.expr_cmp(&right) == Some(std::cmp::Ordering::Less),
        )),
        BinaryOp::Le => Ok(Value::Bool(matches!(
            left.expr_cmp(&right),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        ))),
        BinaryOp::Gt => Ok(Value::Bool(
            left.expr_cmp(&right) == Some(std::cmp::Ordering::Greater),
        )),
        BinaryOp::Ge => Ok(Value::Bool(matches!(
            left.expr_cmp(&right),
            Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
        ))),
        BinaryOp::Add => {
            if matches!(left, Value::String(_)) || matches!(right, Value::String(_)) {
                return Ok(Value::String(format!(
                    "{}{}",
                    left.to_display_string(),
                    right.to_display_string()
                )));
            }
            numeric_op(left, right, |a, b| a.wrapping_add(b), |a, b| a + b)
        }
        BinaryOp::Sub => numeric_op(left, right, |a, b| a.wrapping_sub(b), |a, b| a - b),
        BinaryOp::Mul => numeric_op(left, right, |a, b| a.wrapping_mul(b), |a, b| a * b),
        BinaryOp::Div => {
            let (Some(a), Some(b)) = (left.as_f64(), right.as_f64()) else {
                return Err(ExprError::runtime("operator '/' membutuhkan angka"));
            };
            if b == 0.0 {
                return Err(ExprError::runtime("pembagian dengan nol"));
            }
            Ok(Value::Float(a / b))
        }
        BinaryOp::Mod => match (&left, &right) {
            (Value::Int(a), Value::Int(b)) => {
                if *b == 0 {
                    return Err(ExprError::runtime("modulo dengan nol"));
                }
                Ok(Value::Int(a % b))
            }
            _ => {
                let (Some(a), Some(b)) = (left.as_f64(), right.as_f64()) else {
                    return Err(ExprError::runtime("operator '%' membutuhkan angka"));
                };
                if b == 0.0 {
                    return Err(ExprError::runtime("modulo dengan nol"));
                }
                Ok(Value::Float(a % b))
            }
        },
        BinaryOp::And | BinaryOp::Or => unreachable!("handled via short-circuit"),
    }
}

fn numeric_op(
    left: Value,
    right: Value,
    int_op: impl FnOnce(i64, i64) -> i64,
    float_op: impl FnOnce(f64, f64) -> f64,
) -> Result<Value, ExprError> {
    match (&left, &right) {
        (Value::Int(a), Value::Int(b)) => Ok(Value::Int(int_op(*a, *b))),
        _ => {
            let (Some(a), Some(b)) = (left.as_f64(), right.as_f64()) else {
                return Err(ExprError::runtime("operasi aritmetika membutuhkan angka"));
            };
            Ok(Value::Float(float_op(a, b)))
        }
    }
}

fn apply_pipe(name: &str, input: Value, args: &[Value]) -> Result<Value, ExprError> {
    match name {
        "round" => {
            let Some(num) = input.as_f64() else {
                return Ok(input);
            };
            if let Some(digits) = args.first().and_then(Value::as_i64) {
                let digits = digits.clamp(0, 6) as i32;
                if digits == 0 {
                    Ok(Value::Int(num.round() as i64))
                } else {
                    let factor = 10_f64.powi(digits);
                    Ok(Value::Float((num * factor).round() / factor))
                }
            } else {
                Ok(Value::Int(num.round() as i64))
            }
        }
        "floor" => Ok(input
            .as_f64()
            .map_or(input, |n| Value::Int(n.floor() as i64))),
        "ceil" => Ok(input
            .as_f64()
            .map_or(input, |n| Value::Int(n.ceil() as i64))),
        "abs" => match input {
            Value::Int(i) => Ok(Value::Int(i.abs())),
            Value::Float(f) => Ok(Value::Float(f.abs())),
            other => Ok(other),
        },
        "clamp" => {
            if args.len() < 2 {
                return Err(ExprError::runtime("pipe 'clamp' membutuhkan 2 argumen (min, max)"));
            }
            let (Some(v), Some(lo), Some(hi)) = (
                input.as_f64(),
                args[0].as_f64(),
                args[1].as_f64(),
            ) else {
                return Ok(input);
            };
            let clamped = v.clamp(lo.min(hi), lo.max(hi));
            if matches!(input, Value::Int(_))
                && matches!(args[0], Value::Int(_))
                && matches!(args[1], Value::Int(_))
            {
                Ok(Value::Int(clamped.round() as i64))
            } else {
                Ok(Value::Float(clamped))
            }
        }
        "truncate" => {
            let max_chars = args
                .first()
                .and_then(Value::as_i64)
                .ok_or_else(|| ExprError::runtime("pipe 'truncate' membutuhkan panjang angka"))?
                .max(0) as usize;
            let text = input.to_display_string();
            let count = text.chars().count();
            if count <= max_chars {
                Ok(Value::String(text))
            } else if max_chars == 0 {
                Ok(Value::String(String::new()))
            } else if max_chars == 1 {
                Ok(Value::String("…".to_owned()))
            } else {
                let mut truncated: String = text.chars().take(max_chars - 1).collect();
                truncated.push('…');
                Ok(Value::String(truncated))
            }
        }
        "default" => {
            let fallback = args.first().cloned().unwrap_or(Value::Null);
            let is_empty = match &input {
                Value::Null => true,
                Value::String(s) => s.is_empty(),
                _ => false,
            };
            if is_empty { Ok(fallback) } else { Ok(input) }
        }
        "upper" => Ok(Value::String(input.to_display_string().to_uppercase())),
        "lower" => Ok(Value::String(input.to_display_string().to_lowercase())),
        "trim" => Ok(Value::String(input.to_display_string().trim().to_owned())),
        "len" => {
            let n = match &input {
                Value::String(s) => s.chars().count(),
                Value::List(v) => v.len(),
                Value::Map(m) => m.len(),
                _ => 0,
            };
            Ok(Value::Int(n as i64))
        }
        "first" => Ok(match input {
            Value::List(v) => v.into_iter().next().unwrap_or(Value::Null),
            Value::String(s) => Value::String(s.chars().next().map_or_else(String::new, |c| c.to_string())),
            other => other,
        }),
        "last" => Ok(match input {
            Value::List(v) => v.into_iter().last().unwrap_or(Value::Null),
            Value::String(s) => Value::String(s.chars().next_back().map_or_else(String::new, |c| c.to_string())),
            other => other,
        }),
        "slice" => {
            let resolve_idx = |raw: i64, len: usize| -> usize {
                let len_i = len as i64;
                if raw < 0 {
                    (len_i + raw).clamp(0, len_i) as usize
                } else {
                    raw.clamp(0, len_i) as usize
                }
            };
            match input {
                Value::List(items) => {
                    let len = items.len();
                    let start = args.first().and_then(Value::as_i64).map_or(0, |n| resolve_idx(n, len));
                    let end = args.get(1).and_then(Value::as_i64).map_or(len, |n| resolve_idx(n, len));
                    if start >= end {
                        Ok(Value::List(Vec::new()))
                    } else {
                        Ok(Value::List(items[start..end].to_vec()))
                    }
                }
                Value::String(s) => {
                    let chars: Vec<char> = s.chars().collect();
                    let len = chars.len();
                    let start = args.first().and_then(Value::as_i64).map_or(0, |n| resolve_idx(n, len));
                    let end = args.get(1).and_then(Value::as_i64).map_or(len, |n| resolve_idx(n, len));
                    if start >= end {
                        Ok(Value::String(String::new()))
                    } else {
                        Ok(Value::String(chars[start..end].iter().collect()))
                    }
                }
                other => Ok(other),
            }
        }
        "join" => {
            let sep = args.first().map_or(", ".to_owned(), Value::to_display_string);
            match input {
                Value::List(items) => {
                    let parts: Vec<String> = items.iter().map(Value::to_display_string).collect();
                    Ok(Value::String(parts.join(&sep)))
                }
                other => Ok(Value::String(other.to_display_string())),
            }
        }
        other => Err(ExprError::runtime(format!("formatter pipe tidak dikenal: '{other}'"))),
    }
}

// ─── Lexer ────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum TokenKind {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Null,
    Ident(String),
    DollarValue,
    DollarOutput,
    LParen,
    RParen,
    Comma,
    Dot,
    Question,
    Colon,
    Pipe,
    OrOr,
    AndAnd,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
}

impl TokenKind {
    fn describe(&self) -> String {
        match self {
            Self::Int(i) => i.to_string(),
            Self::Float(f) => f.to_string(),
            Self::Str(s) => format!("'{s}'"),
            Self::Bool(b) => b.to_string(),
            Self::Null => "null".to_owned(),
            Self::Ident(id) => id.clone(),
            Self::DollarValue => "$value".to_owned(),
            Self::DollarOutput => "$output".to_owned(),
            Self::LParen => "(".to_owned(),
            Self::RParen => ")".to_owned(),
            Self::Comma => ",".to_owned(),
            Self::Dot => ".".to_owned(),
            Self::Question => "?".to_owned(),
            Self::Colon => ":".to_owned(),
            Self::Pipe => "|".to_owned(),
            Self::OrOr => "||".to_owned(),
            Self::AndAnd => "&&".to_owned(),
            Self::EqEq => "==".to_owned(),
            Self::BangEq => "!=".to_owned(),
            Self::Lt => "<".to_owned(),
            Self::Le => "<=".to_owned(),
            Self::Gt => ">".to_owned(),
            Self::Ge => ">=".to_owned(),
            Self::Plus => "+".to_owned(),
            Self::Minus => "-".to_owned(),
            Self::Star => "*".to_owned(),
            Self::Slash => "/".to_owned(),
            Self::Percent => "%".to_owned(),
            Self::Bang => "!".to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    pos: usize,
}

fn tokenize(input: &str) -> Result<Vec<Token>, ExprError> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut tokens = Vec::new();

    while i < bytes.len() {
        let ch = bytes[i];
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        match ch {
            b'(' => {
                tokens.push(Token { kind: TokenKind::LParen, pos: start });
                i += 1;
            }
            b')' => {
                tokens.push(Token { kind: TokenKind::RParen, pos: start });
                i += 1;
            }
            b',' => {
                tokens.push(Token { kind: TokenKind::Comma, pos: start });
                i += 1;
            }
            b'.' => {
                tokens.push(Token { kind: TokenKind::Dot, pos: start });
                i += 1;
            }
            b'?' => {
                tokens.push(Token { kind: TokenKind::Question, pos: start });
                i += 1;
            }
            b':' => {
                tokens.push(Token { kind: TokenKind::Colon, pos: start });
                i += 1;
            }
            b'+' => {
                tokens.push(Token { kind: TokenKind::Plus, pos: start });
                i += 1;
            }
            b'-' => {
                tokens.push(Token { kind: TokenKind::Minus, pos: start });
                i += 1;
            }
            b'*' => {
                tokens.push(Token { kind: TokenKind::Star, pos: start });
                i += 1;
            }
            b'/' => {
                tokens.push(Token { kind: TokenKind::Slash, pos: start });
                i += 1;
            }
            b'%' => {
                tokens.push(Token { kind: TokenKind::Percent, pos: start });
                i += 1;
            }
            b'|' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'|' {
                    tokens.push(Token { kind: TokenKind::OrOr, pos: start });
                    i += 2;
                } else {
                    tokens.push(Token { kind: TokenKind::Pipe, pos: start });
                    i += 1;
                }
            }
            b'&' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'&' {
                    tokens.push(Token { kind: TokenKind::AndAnd, pos: start });
                    i += 2;
                } else {
                    return Err(ExprError::at(start, "operator '&' tunggal tidak didukung; gunakan '&&'"));
                }
            }
            b'=' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token { kind: TokenKind::EqEq, pos: start });
                    i += 2;
                } else {
                    return Err(ExprError::at(start, "operator '=' tunggal tidak didukung; gunakan '=='"));
                }
            }
            b'!' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token { kind: TokenKind::BangEq, pos: start });
                    i += 2;
                } else {
                    tokens.push(Token { kind: TokenKind::Bang, pos: start });
                    i += 1;
                }
            }
            b'<' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token { kind: TokenKind::Le, pos: start });
                    i += 2;
                } else {
                    tokens.push(Token { kind: TokenKind::Lt, pos: start });
                    i += 1;
                }
            }
            b'>' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token { kind: TokenKind::Ge, pos: start });
                    i += 2;
                } else {
                    tokens.push(Token { kind: TokenKind::Gt, pos: start });
                    i += 1;
                }
            }
            b'\'' | b'"' => {
                let quote = ch as char;
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                let slice = &input[i..];
                let mut chars = slice.char_indices();
                while let Some((off, c)) = chars.next() {
                    if c == '\\' {
                        let Some((_, esc)) = chars.next() else {
                            return Err(ExprError::at(start, "escape sequence tidak lengkap di string"));
                        };
                        match esc {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            '\\' => s.push('\\'),
                            '\'' => s.push('\''),
                            '"' => s.push('"'),
                            other => {
                                s.push('\\');
                                s.push(other);
                            }
                        }
                    } else if c == quote {
                        i += off + c.len_utf8();
                        closed = true;
                        break;
                    } else {
                        s.push(c);
                    }
                }
                if !closed {
                    return Err(ExprError::at(start, "string literal tidak ditutup"));
                }
                tokens.push(Token { kind: TokenKind::Str(s), pos: start });
            }
            b'$' => {
                i += 1;
                let id_start = i;
                while i < bytes.len() && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                let name = &input[id_start..i];
                match name {
                    "value" => tokens.push(Token { kind: TokenKind::DollarValue, pos: start }),
                    "output" => tokens.push(Token { kind: TokenKind::DollarOutput, pos: start }),
                    _ => {
                        return Err(ExprError::at(
                            start,
                            format!(
                                "variabel spesial '${name}' tidak dikenal (hanya '$value' atau '$output')"
                            ),
                        ));
                    }
                }
            }
            b'0'..=b'9' => {
                let mut is_float = false;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    is_float = true;
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let raw = &input[start..i];
                if is_float {
                    let f = raw
                        .parse::<f64>()
                        .map_err(|_| ExprError::at(start, format!("angka float tidak valid '{raw}'")))?;
                    tokens.push(Token { kind: TokenKind::Float(f), pos: start });
                } else {
                    let n = raw
                        .parse::<i64>()
                        .map_err(|_| ExprError::at(start, format!("angka bulat tidak valid '{raw}'")))?;
                    tokens.push(Token { kind: TokenKind::Int(n), pos: start });
                }
            }
            c if is_ident_start(c) => {
                while i < bytes.len() && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                let word = &input[start..i];
                let kind = match word {
                    "true" => TokenKind::Bool(true),
                    "false" => TokenKind::Bool(false),
                    "null" => TokenKind::Null,
                    _ => TokenKind::Ident(word.to_owned()),
                };
                tokens.push(Token { kind, pos: start });
            }
            _ => {
                let bad = input[start..].chars().next().unwrap_or('?');
                return Err(ExprError::at(start, format!("karakter tak terduga '{bad}'")));
            }
        }
    }

    Ok(tokens)
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

// ─── Recursive-Descent Parser ─────────────────────────────────────────────────

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn bump(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn matches(&mut self, expected: &TokenKind) -> bool {
        if self.peek().is_some_and(|t| &t.kind == expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind, msg: &str) -> Result<Token, ExprError> {
        match self.bump() {
            Some(tok) if &tok.kind == expected => Ok(tok),
            Some(tok) => Err(ExprError::at(tok.pos, msg)),
            None => Err(ExprError::at(
                self.tokens.last().map_or(0, |t| t.pos + 1),
                msg,
            )),
        }
    }

    // ternary := or ( '?' ternary ':' ternary )?
    fn parse_ternary(&mut self) -> Result<Expr, ExprError> {
        let cond = self.parse_or()?;
        if self.matches(&TokenKind::Question) {
            let then_branch = self.parse_ternary()?;
            self.expect(&TokenKind::Colon, "diharapkan ':' pada operator ternary")?;
            let else_branch = self.parse_ternary()?;
            Ok(Expr::Ternary {
                cond: Box::new(cond),
                then_branch: Box::new(then_branch),
                else_branch: Box::new(else_branch),
            })
        } else {
            Ok(cond)
        }
    }

    fn parse_or(&mut self) -> Result<Expr, ExprError> {
        let mut left = self.parse_and()?;
        while self.matches(&TokenKind::OrOr) {
            let right = self.parse_and()?;
            left = Expr::Binary {
                op: BinaryOp::Or,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, ExprError> {
        let mut left = self.parse_equality()?;
        while self.matches(&TokenKind::AndAnd) {
            let right = self.parse_equality()?;
            left = Expr::Binary {
                op: BinaryOp::And,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, ExprError> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = if self.matches(&TokenKind::EqEq) {
                BinaryOp::Eq
            } else if self.matches(&TokenKind::BangEq) {
                BinaryOp::Ne
            } else {
                break;
            };
            let right = self.parse_comparison()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ExprError> {
        let mut left = self.parse_pipe()?;
        loop {
            let op = if self.matches(&TokenKind::Lt) {
                BinaryOp::Lt
            } else if self.matches(&TokenKind::Le) {
                BinaryOp::Le
            } else if self.matches(&TokenKind::Gt) {
                BinaryOp::Gt
            } else if self.matches(&TokenKind::Ge) {
                BinaryOp::Ge
            } else {
                break;
            };
            let right = self.parse_pipe()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    // pipe := additive ( '|' ident ( '(' arg_list? ')' )? )*
    // Binds tighter than comparisons/equality/logical operators so `items | len > 0` works directly.
    fn parse_pipe(&mut self) -> Result<Expr, ExprError> {
        let mut expr = self.parse_additive()?;
        while self.matches(&TokenKind::Pipe) {
            let tok = self.bump().ok_or_else(|| {
                ExprError::at(
                    self.tokens.last().map_or(0, |t| t.pos + 1),
                    "diharapkan nama formatter setelah '|'",
                )
            })?;
            let TokenKind::Ident(name) = tok.kind else {
                return Err(ExprError::at(
                    tok.pos,
                    format!("diharapkan nama formatter setelah '|', bukan '{}'", tok.kind.describe()),
                ));
            };
            let args = if self.matches(&TokenKind::LParen) {
                self.parse_arg_list()?
            } else {
                Vec::new()
            };
            expr = Expr::Pipe {
                input: Box::new(expr),
                pipe: PipeCall { name, args },
            };
        }
        Ok(expr)
    }

    fn parse_additive(&mut self) -> Result<Expr, ExprError> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = if self.matches(&TokenKind::Plus) {
                BinaryOp::Add
            } else if self.matches(&TokenKind::Minus) {
                BinaryOp::Sub
            } else {
                break;
            };
            let right = self.parse_multiplicative()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, ExprError> {
        let mut left = self.parse_unary()?;
        loop {
            let op = if self.matches(&TokenKind::Star) {
                BinaryOp::Mul
            } else if self.matches(&TokenKind::Slash) {
                BinaryOp::Div
            } else if self.matches(&TokenKind::Percent) {
                BinaryOp::Mod
            } else {
                break;
            };
            let right = self.parse_unary()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, ExprError> {
        if self.matches(&TokenKind::Bang) {
            return Ok(Expr::Unary {
                op: UnaryOp::Not,
                expr: Box::new(self.parse_unary()?),
            });
        }
        if self.matches(&TokenKind::Minus) {
            return Ok(Expr::Unary {
                op: UnaryOp::Neg,
                expr: Box::new(self.parse_unary()?),
            });
        }
        if self.matches(&TokenKind::Plus) {
            return Ok(Expr::Unary {
                op: UnaryOp::Pos,
                expr: Box::new(self.parse_unary()?),
            });
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr, ExprError> {
        let tok = self.bump().ok_or_else(|| {
            ExprError::at(
                self.tokens.last().map_or(0, |t| t.pos + 1),
                "ekspresi tidak lengkap",
            )
        })?;

        match tok.kind {
            TokenKind::Int(i) => Ok(Expr::Literal(Value::Int(i))),
            TokenKind::Float(f) => Ok(Expr::Literal(Value::Float(f))),
            TokenKind::Str(s) => Ok(Expr::Literal(Value::String(s))),
            TokenKind::Bool(b) => Ok(Expr::Literal(Value::Bool(b))),
            TokenKind::Null => Ok(Expr::Literal(Value::Null)),
            TokenKind::LParen => {
                let inner = self.parse_ternary()?;
                self.expect(&TokenKind::RParen, "diharapkan ')' penutup")?;
                Ok(inner)
            }
            TokenKind::DollarOutput => Ok(Expr::Output),
            TokenKind::DollarValue => {
                let mut fields = Vec::new();
                while self.matches(&TokenKind::Dot) {
                    fields.push(self.expect_path_segment()?);
                }
                Ok(Expr::EventValue(fields))
            }
            TokenKind::Ident(first) => {
                let mut path = first;
                while self.matches(&TokenKind::Dot) {
                    let seg = self.expect_path_segment()?;
                    path.push('.');
                    path.push_str(&seg);
                }
                if self.matches(&TokenKind::LParen) {
                    let args = self.parse_arg_list()?;
                    Ok(Expr::Call { name: path, args })
                } else {
                    Ok(Expr::Path(path))
                }
            }
            other => Err(ExprError::at(
                tok.pos,
                format!("token tak terduga '{}'", other.describe()),
            )),
        }
    }

    fn expect_path_segment(&mut self) -> Result<String, ExprError> {
        let tok = self.bump().ok_or_else(|| {
            ExprError::at(
                self.tokens.last().map_or(0, |t| t.pos + 1),
                "diharapkan nama properti setelah '.'",
            )
        })?;
        match tok.kind {
            TokenKind::Ident(id) => Ok(id),
            TokenKind::Int(i) if i >= 0 => Ok(i.to_string()),
            other => Err(ExprError::at(
                tok.pos,
                format!("segmen path tidak valid '{}' setelah '.'", other.describe()),
            )),
        }
    }

    fn parse_arg_list(&mut self) -> Result<Vec<Expr>, ExprError> {
        let mut args = Vec::new();
        if self.matches(&TokenKind::RParen) {
            return Ok(args);
        }
        loop {
            args.push(self.parse_ternary()?);
            if self.matches(&TokenKind::Comma) {
                continue;
            }
            self.expect(&TokenKind::RParen, "diharapkan ',' atau ')' pada daftar argumen")?;
            break;
        }
        Ok(args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    #[test]
    fn evaluates_literals_arithmetic_precedence_and_comparisons() {
        let bus = StateBus::new();
        let scope = EvalScope::empty();

        assert_eq!(Expr::parse("2 + 3 * 4").unwrap().eval(&bus, &scope).unwrap(), Value::Int(14));
        assert_eq!(Expr::parse("(2 + 3) * 4").unwrap().eval(&bus, &scope).unwrap(), Value::Int(20));
        assert_eq!(Expr::parse("-5 + 12 / 4").unwrap().eval(&bus, &scope).unwrap(), Value::Float(-2.0));
        assert_eq!(Expr::parse("17 % 5").unwrap().eval(&bus, &scope).unwrap(), Value::Int(2));
        assert_eq!(Expr::parse("5 == 5.0 && 3 < 4").unwrap().eval(&bus, &scope).unwrap(), Value::Bool(true));
        assert_eq!(Expr::parse("!false || false").unwrap().eval(&bus, &scope).unwrap(), Value::Bool(true));
        assert_eq!(Expr::parse("'Vol: ' + 75 + '%'").unwrap().eval(&bus, &scope).unwrap(), Value::from("Vol: 75%"));
        assert!(Expr::parse("10 / 0").unwrap().eval(&bus, &scope).is_err());
    }

    #[test]
    fn evaluates_paths_ternary_short_circuit_and_local_scope() {
        let bus = StateBus::new();
        bus.set("media.playing", true);
        bus.set("media.title", "Bohemian Rhapsody");

        let icon_expr = Expr::parse(
            "media.playing ? 'media-playback-pause-symbolic' : 'media-playback-start-symbolic'",
        )
        .unwrap();
        assert_eq!(
            icon_expr.eval(&bus, &EvalScope::empty()).unwrap(),
            Value::from("media-playback-pause-symbolic")
        );

        // Short-circuit: else branch (1 / 0) must not be evaluated when condition is true.
        let sc = Expr::parse("true ? 42 : (1 / 0)").unwrap();
        assert_eq!(sc.eval(&bus, &EvalScope::empty()).unwrap(), Value::Int(42));
        assert_eq!(
            Expr::parse("false && (1 / 0 == 0)")
                .unwrap()
                .eval(&bus, &EvalScope::empty())
                .unwrap(),
            Value::Bool(false)
        );

        // Local loop variable overrides / resolves nested map paths (`ws.is_focused`).
        let mut ws = BTreeMap::new();
        ws.insert("id".to_owned(), Value::Int(3));
        ws.insert("is_focused".to_owned(), Value::Bool(true));
        let scope = EvalScope::empty().with_local("ws", Value::Map(ws));
        assert_eq!(
            Expr::parse("ws.is_focused").unwrap().eval(&bus, &scope).unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn evaluates_pipes_round_truncate_and_default_chaining() {
        let bus = StateBus::new();
        bus.set("audio.volume", 74.6);
        bus.set("media.title", "Lagu Sangat Panjang Sekali Untuk Bar");
        bus.set("wifi.ssid", "");

        let scope = EvalScope::empty();
        assert_eq!(
            Expr::parse("audio.volume | round").unwrap().eval(&bus, &scope).unwrap(),
            Value::Int(75)
        );
        assert_eq!(
            Expr::parse("12.3456 | round(2)").unwrap().eval(&bus, &scope).unwrap(),
            Value::Float(12.35)
        );
        assert_eq!(
            Expr::parse("4.9 | floor").unwrap().eval(&bus, &scope).unwrap(),
            Value::Int(4)
        );
        assert_eq!(
            Expr::parse("4.1 | ceil").unwrap().eval(&bus, &scope).unwrap(),
            Value::Int(5)
        );
        assert_eq!(
            Expr::parse("-9 | abs").unwrap().eval(&bus, &scope).unwrap(),
            Value::Int(9)
        );
        assert_eq!(
            Expr::parse("140 | clamp(0, 100)").unwrap().eval(&bus, &scope).unwrap(),
            Value::Int(100)
        );
        assert_eq!(
            Expr::parse("'  Shellie  ' | trim | upper").unwrap().eval(&bus, &scope).unwrap(),
            Value::from("SHELLIE")
        );
        assert_eq!(
            Expr::parse("'HELLO' | lower | len").unwrap().eval(&bus, &scope).unwrap(),
            Value::Int(5)
        );
        assert_eq!(
            Expr::parse("media.title | truncate(10)").unwrap().eval(&bus, &scope).unwrap(),
            Value::from("Lagu Sang…")
        );
        assert_eq!(
            Expr::parse("wifi.ssid | default('Offline')").unwrap().eval(&bus, &scope).unwrap(),
            Value::from("Offline")
        );
        assert_eq!(
            Expr::parse("missing.key | default('fallback value') | truncate(9)")
                .unwrap()
                .eval(&bus, &scope)
                .unwrap(),
            Value::from("fallback…")
        );
        // Numeric 0 is NOT empty and should not trigger default().
        assert_eq!(
            Expr::parse("0 | default(99)").unwrap().eval(&bus, &scope).unwrap(),
            Value::Int(0)
        );
    }

    #[test]
    fn executes_action_calls_with_dollar_value_and_blocks_in_pure_eval() {
        let bus = StateBus::new();
        let captured = Rc::new(RefCell::new(Vec::<Value>::new()));
        let cap_cb = Rc::clone(&captured);
        bus.register_action("audio.set_volume", move |args| {
            *cap_cb.borrow_mut() = args.to_vec();
        });

        let expr = Expr::parse("audio.set_volume($value)").unwrap();
        let scope = EvalScope::empty().with_event_value(68i64);

        // Pure eval refuses side-effecting action calls.
        assert!(expr.eval(&bus, &scope).is_err());

        // Exec dispatches the action with `$value` resolved.
        expr.exec(&bus, &scope).unwrap();
        assert_eq!(*captured.borrow(), vec![Value::Int(68)]);

        // Nested `$value.level` and mutable EvalScope helpers.
        let mut payload = BTreeMap::new();
        payload.insert("level".to_owned(), Value::Int(92));
        let mut mut_scope = EvalScope::empty();
        mut_scope.set_local("delta", 3i64);
        mut_scope.set_event_value(Value::Map(payload));
        Expr::parse("audio.set_volume($value.level + delta)")
            .unwrap()
            .exec(&bus, &mut_scope)
            .unwrap();
        assert_eq!(*captured.borrow(), vec![Value::Int(95)]);
    }

    #[test]
    fn collects_exact_referenced_keys_and_namespaces() {
        let expr = Expr::parse(
            "media.playing ? media.title | truncate(28) : wifi.ssid | default(clock.time)",
        )
        .unwrap();
        let expected: HashSet<String> = [
            "media.playing".to_owned(),
            "media.title".to_owned(),
            "wifi.ssid".to_owned(),
            "clock.time".to_owned(),
        ]
        .into_iter()
        .collect();
        assert_eq!(expr.referenced_keys(), expected);

        let ns: HashSet<String> = ["media", "wifi", "clock"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert_eq!(expr.referenced_namespaces(), ns);

        // Action calls must NOT include the action name or `$value`, only argument paths.
        let action_expr = Expr::parse("niri.focus_workspace(ws.id, $value)").unwrap();
        let mut only_ws = HashSet::new();
        only_ws.insert("ws.id".to_owned());
        assert_eq!(action_expr.referenced_keys(), only_ws);

        let local_roots: HashSet<&str> = ["ws"].into_iter().collect();
        assert!(action_expr.referenced_keys_excluding(&local_roots).is_empty());
    }

    #[test]
    fn parses_and_evaluates_template_strings_and_rejects_bad_syntax_cleanly() {
        let bus = StateBus::new();
        bus.set("audio.volume", 83.4);
        bus.set("accent", "sky");

        let tpl = TemplateString::parse("card accent-{{ accent }} ({{ audio.volume | round }}%)").unwrap();
        assert!(!tpl.is_static());
        assert_eq!(
            tpl.eval(&bus, &EvalScope::empty()).unwrap(),
            "card accent-sky (83%)"
        );
        assert!(tpl.referenced_keys().contains("audio.volume"));
        assert!(tpl.referenced_keys().contains("accent"));

        // Malformed inputs always return Err, never panic.
        for bad in [
            "",
            "1 +",
            "(1 + 2",
            "'unterminated",
            "a = 1",
            "a & b",
            "a ? b",
            "a | 123",
            "$unknown",
            "a.",
        ] {
            assert!(Expr::parse(bad).is_err(), "expected syntax error for {bad:?}");
        }
        assert!(TemplateString::parse("hello {{ unclosed").is_err());
    }

    #[test]
    fn supports_pipe_precedence_before_comparisons_and_dollar_output() {
        let bus = StateBus::new();
        bus.set("clipboard.items", Value::List(vec![Value::from("a"), Value::from("b")]));
        bus.set("launcher.results", Value::List(Vec::new()));

        let scope = EvalScope::empty();
        assert_eq!(
            Expr::parse("clipboard.items | len > 0").unwrap().eval(&bus, &scope).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            Expr::parse("launcher.results | len == 0").unwrap().eval(&bus, &scope).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            Expr::parse("launcher.results | len == 0 && clipboard.items | len >= 2")
                .unwrap()
                .eval(&bus, &scope)
                .unwrap(),
            Value::Bool(true)
        );

        let out_expr = Expr::parse("overlay.toggle('wallpaper', $output)").unwrap();
        assert!(out_expr.referenced_keys().is_empty());
        assert_eq!(
            Expr::parse("$output").unwrap().eval(&bus, &scope).unwrap(),
            Value::from("")
        );
        let scoped = EvalScope::empty().with_local("$output", "eDP-1");
        assert_eq!(
            Expr::parse("$output").unwrap().eval(&bus, &scoped).unwrap(),
            Value::from("eDP-1")
        );
    }

    #[test]
    fn supports_collection_pipes_slice_first_last_and_join() {
        let bus = StateBus::new();
        bus.set(
            "items",
            Value::List(vec![
                Value::from("alpha"),
                Value::from("beta"),
                Value::from("gamma"),
                Value::from("delta"),
            ]),
        );
        bus.set("empty", Value::List(Vec::new()));
        let scope = EvalScope::empty();

        assert_eq!(
            Expr::parse("items | first").unwrap().eval(&bus, &scope).unwrap(),
            Value::from("alpha")
        );
        assert_eq!(
            Expr::parse("items | last").unwrap().eval(&bus, &scope).unwrap(),
            Value::from("delta")
        );
        assert_eq!(
            Expr::parse("empty | first").unwrap().eval(&bus, &scope).unwrap(),
            Value::Null
        );
        assert_eq!(
            Expr::parse("empty | last").unwrap().eval(&bus, &scope).unwrap(),
            Value::Null
        );
        assert_eq!(
            Expr::parse("items | slice(1, 3) | join(' - ')")
                .unwrap()
                .eval(&bus, &scope)
                .unwrap(),
            Value::from("beta - gamma")
        );
        assert_eq!(
            Expr::parse("items | slice(-2) | join(',')")
                .unwrap()
                .eval(&bus, &scope)
                .unwrap(),
            Value::from("gamma,delta")
        );
        assert_eq!(
            Expr::parse("items | slice(3, 1) | len")
                .unwrap()
                .eval(&bus, &scope)
                .unwrap(),
            Value::Int(0)
        );
        assert_eq!(
            Expr::parse("'shellie' | slice(0, 4)")
                .unwrap()
                .eval(&bus, &scope)
                .unwrap(),
            Value::from("shel")
        );
    }
}
