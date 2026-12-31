#![allow(dead_code)]

use std::collections::HashSet;

use super::expr::{Expr, TemplateSegment};
use super::template::{AttrValue, ElementNode, TemplateNode};

/// Boolean service activation flags computed statically from active XML widget templates
/// so unused backends do not need to run when Lazy Service Activation is enabled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequiredServices {
    pub niri: bool,
    pub overlay: bool,
    pub clock: bool,
    pub audio: bool,
    pub brightness: bool,
    pub wifi: bool,
    pub bluetooth: bool,
    pub power: bool,
    pub media: bool,
    pub clipboard: bool,
    pub notifications: bool,
    pub tray: bool,
    pub wallpaper: bool,
}

/// Complete static dependency analysis across all expanded declarative templates.
#[derive(Debug, Clone, Default)]
pub struct ServicePlan {
    pub signal_keys: HashSet<String>,
    pub namespaces: HashSet<String>,
    pub custom_sources: HashSet<String>,
    pub services: RequiredServices,
}

impl ServicePlan {
    pub fn analyze(nodes: &[TemplateNode]) -> Self {
        let mut plan = Self::default();
        let locals = HashSet::new();
        for node in nodes {
            walk_node(node, &locals, &mut plan);
        }
        plan.services = RequiredServices {
            niri: plan.is_needed("niri"),
            overlay: plan.is_needed("overlay"),
            clock: plan.is_needed("clock"),
            audio: plan.is_needed("audio"),
            brightness: plan.is_needed("brightness"),
            wifi: plan.is_needed("wifi"),
            bluetooth: plan.is_needed("bluetooth"),
            power: plan.is_needed("power"),
            media: plan.is_needed("media"),
            clipboard: plan.is_needed("clipboard"),
            notifications: plan.is_needed("notifications"),
            tray: plan.is_needed("tray"),
            wallpaper: plan.is_needed("wallpaper"),
        };
        plan
    }

    pub fn is_needed(&self, namespace: &str) -> bool {
        self.namespaces.contains(namespace)
    }
}

fn walk_node(node: &TemplateNode, locals: &HashSet<String>, plan: &mut ServicePlan) {
    match node {
        TemplateNode::Source(src) => {
            plan.custom_sources.insert(src.name.clone());
            plan.namespaces.insert("source".to_owned());
        }
        TemplateNode::Slot { .. } | TemplateNode::State { .. } | TemplateNode::Bind { .. } => {}
        TemplateNode::If { test, children, .. } => {
            record_expr(test, locals, plan);
            for ch in children {
                walk_node(ch, locals, plan);
            }
        }
        TemplateNode::For {
            item_var,
            list_expr,
            key_expr,
            children,
            ..
        }
        | TemplateNode::List {
            item_var,
            list_expr,
            key_expr,
            children,
            ..
        } => {
            record_expr(list_expr, locals, plan);
            let mut inner_locals = locals.clone();
            inner_locals.insert(item_var.clone());
            if let Some(key) = key_expr {
                record_expr(key, &inner_locals, plan);
            }
            for ch in children {
                walk_node(ch, &inner_locals, plan);
            }
        }
        TemplateNode::Element(el) => walk_element(el, locals, plan),
    }
}

fn walk_element(el: &ElementNode, locals: &HashSet<String>, plan: &mut ServicePlan) {
    if let Some(ref cond) = el.if_expr {
        record_expr(cond, locals, plan);
    }
    for (_, expr) in &el.class_bindings {
        record_expr(expr, locals, plan);
    }
    for (_, expr) in &el.events {
        record_expr(expr, locals, plan);
        for ns in expr.referenced_action_namespaces() {
            plan.namespaces.insert(ns);
        }
    }
    for (attr_name, val) in &el.attrs {
        match val {
            AttrValue::Template(tpl) => {
                for seg in &tpl.segments {
                    if let TemplateSegment::Expr(expr) = seg {
                        record_expr(expr, locals, plan);
                    }
                }
            }
            AttrValue::Static(raw)
                if matches!(
                    attr_name.as_str(),
                    "visible" | "disabled" | "active" | "value"
                ) =>
            {
                if let Ok(expr) = Expr::parse(raw.trim()) {
                    record_expr(&expr, locals, plan);
                }
            }
            AttrValue::Static(_) => {}
        }
    }
    for ch in &el.children {
        walk_node(ch, locals, plan);
    }
}

fn record_expr(expr: &Expr, locals: &HashSet<String>, plan: &mut ServicePlan) {
    let local_refs: HashSet<&str> = locals.iter().map(String::as_str).collect();
    for key in expr.referenced_keys_excluding(&local_refs) {
        if let Some((ns, rest)) = key.split_once('.') {
            plan.namespaces.insert(ns.to_owned());
            if ns == "source"
                && let Some(src_name) = rest.split('.').next()
            {
                plan.custom_sources.insert(src_name.to_owned());
            }
        }
        plan.signal_keys.insert(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::template::{ComponentRegistry, expand_nodes, parse_file};

    #[test]
    fn analyzes_exact_required_services_for_mini_media_and_bar_examples() {
        let bento = parse_file(
            "BentoCard.xml",
            include_str!("../../docs/archive/v2/examples/widgets/BentoCard.xml"),
        )
        .unwrap();
        let mut reg = ComponentRegistry::new();
        for c in bento.components {
            reg.register(c);
        }

        // 1) mini-media.xml alone only requires `media` (not wifi, bluetooth, niri, audio, etc.)
        let mini = parse_file(
            "mini-media.xml",
            include_str!("../../docs/archive/v2/examples/widgets/mini-media.xml"),
        )
        .unwrap();
        let mini_exp = expand_nodes(&mini.nodes, &reg).unwrap();
        let mini_plan = ServicePlan::analyze(&mini_exp);

        assert!(mini_plan.services.media);
        assert!(!mini_plan.services.wifi);
        assert!(!mini_plan.services.bluetooth);
        assert!(!mini_plan.services.niri);
        assert!(!mini_plan.services.audio);
        assert!(!mini_plan.services.power);
        assert!(mini_plan.signal_keys.contains("media.has_player"));
        assert!(mini_plan.signal_keys.contains("media.title"));
        assert!(mini_plan.signal_keys.contains("media.art_url"));

        // 2) bar.xml requires niri, overlay, wifi, audio, clock — and NOT bluetooth/media/power/tray
        let bar = parse_file(
            "bar.xml",
            include_str!("../../docs/archive/v2/examples/widgets/bar.xml"),
        )
        .unwrap();
        let bar_exp = expand_nodes(&bar.nodes, &reg).unwrap();
        let bar_plan = ServicePlan::analyze(&bar_exp);

        assert!(bar_plan.services.niri);
        assert!(bar_plan.services.overlay);
        assert!(bar_plan.services.wifi);
        assert!(bar_plan.services.audio);
        assert!(bar_plan.services.clock);
        assert!(!bar_plan.services.bluetooth);
        assert!(!bar_plan.services.media);
        assert!(!bar_plan.services.power);
        assert!(!bar_plan.services.tray);
        // Loop variable `ws` must NOT leak into global namespaces!
        assert!(!bar_plan.namespaces.contains("ws"));
    }
}
