use std::cell::{Cell, RefCell};

use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use super::template::ElementNode;

/// Optional sizing constraints attached to any declarative widget via [`LayoutBin`].
/// Ordinary widgets without any of these attributes are never wrapped (zero overhead).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LayoutConstraints {
    pub min_width: Option<i32>,
    pub min_height: Option<i32>,
    pub max_width: Option<i32>,
    pub max_height: Option<i32>,
    pub fixed_width: Option<i32>,
    pub fixed_height: Option<i32>,
}

impl LayoutConstraints {
    pub(crate) fn from_element(el: &ElementNode) -> Self {
        let parse_pos = |name: &str| {
            el.static_attr(name)
                .and_then(|s| s.trim().parse::<i32>().ok())
                .filter(|&v| v > 0)
        };
        let is_scroll = el.tag == "scroll";
        Self {
            min_width: parse_pos("min-width"),
            min_height: parse_pos("min-height"),
            // `<scroll>` already applies `max-width`/`max-height` natively via ScrolledWindow.
            max_width: (!is_scroll).then(|| parse_pos("max-width")).flatten(),
            max_height: (!is_scroll).then(|| parse_pos("max-height")).flatten(),
            fixed_width: parse_pos("fixed-width"),
            fixed_height: parse_pos("fixed-height"),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.min_width.is_none()
            && self.min_height.is_none()
            && self.max_width.is_none()
            && self.max_height.is_none()
            && self.fixed_width.is_none()
            && self.fixed_height.is_none()
    }

    pub(crate) fn constrains_width(&self) -> bool {
        self.fixed_width.is_some() || self.max_width.is_some()
    }

    pub(crate) fn constrains_height(&self) -> bool {
        self.fixed_height.is_some() || self.max_height.is_some()
    }

    /// Formats active constraints concisely for `shellie inspect --tree`.
    pub(crate) fn format_summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(v) = self.min_width {
            parts.push(format!("min-w={v}"));
        }
        if let Some(v) = self.max_width {
            parts.push(format!("max-w={v}"));
        }
        if let Some(v) = self.fixed_width {
            parts.push(format!("fixed-w={v}"));
        }
        if let Some(v) = self.min_height {
            parts.push(format!("min-h={v}"));
        }
        if let Some(v) = self.max_height {
            parts.push(format!("max-h={v}"));
        }
        if let Some(v) = self.fixed_height {
            parts.push(format!("fixed-h={v}"));
        }
        parts.join(",")
    }
}

/// Pure single-axis size clamp used by [`LayoutBin`]'s `measure`.
/// Precedence: `fixed` > `min`/`max` (with `min` safely lifting `max` if contradictory).
pub(crate) fn clamp_axis(
    child_min: i32,
    child_nat: i32,
    min_c: Option<i32>,
    max_c: Option<i32>,
    fixed_c: Option<i32>,
) -> (i32, i32) {
    if let Some(f) = fixed_c.filter(|&v| v > 0) {
        return (f, f);
    }
    let lo = min_c.unwrap_or(0).max(0);
    let mut c_min = child_min.max(lo);
    let mut c_nat = child_nat.max(lo);
    if let Some(hi) = max_c.filter(|&v| v > 0) {
        let hi_eff = hi.max(lo);
        c_min = c_min.min(hi_eff);
        c_nat = c_nat.min(hi_eff);
    }
    (c_min, c_nat.max(c_min))
}

/// Pure cross-axis `for_size` clamp when measuring the opposite orientation.
pub(crate) fn clamp_for_size(for_size: i32, fixed_other: Option<i32>, max_other: Option<i32>) -> i32 {
    if let Some(f) = fixed_other.filter(|&v| v > 0) {
        f
    } else if let Some(m) = max_other.filter(|&v| v > 0) {
        if for_size > 0 { for_size.min(m) } else { m }
    } else {
        for_size
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LayoutBin {
        pub child: RefCell<Option<gtk4::Widget>>,
        pub(crate) constraints: Cell<LayoutConstraints>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LayoutBin {
        const NAME: &'static str = "ShellieLayoutBin";
        type Type = super::LayoutBin;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for LayoutBin {
        fn dispose(&self) {
            if let Some(child) = self.child.borrow_mut().take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for LayoutBin {
        fn measure(&self, orientation: gtk4::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let c = self.constraints.get();
            let (min_c, max_c, fixed_c, fixed_other, max_other) = match orientation {
                gtk4::Orientation::Horizontal => (
                    c.min_width,
                    c.max_width,
                    c.fixed_width,
                    c.fixed_height,
                    c.max_height,
                ),
                gtk4::Orientation::Vertical => (
                    c.min_height,
                    c.max_height,
                    c.fixed_height,
                    c.fixed_width,
                    c.max_width,
                ),
                _ => return (0, 0, -1, -1),
            };

            if let Some(f) = fixed_c.filter(|&v| v > 0) {
                return (f, f, -1, -1);
            }

            let eff_for = clamp_for_size(for_size, fixed_other, max_other);
            let (child_min, child_nat, min_b, nat_b) = if let Some(child) = self.child.borrow().as_ref()
                && child.should_layout()
            {
                child.measure(orientation, eff_for)
            } else {
                (0, 0, -1, -1)
            };

            let (c_min, c_nat) = clamp_axis(child_min, child_nat, min_c, max_c, fixed_c);
            (c_min, c_nat, min_b, nat_b)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let c = self.constraints.get();
            let alloc_w = if let Some(f) = c.fixed_width.filter(|&v| v > 0) {
                width.min(f)
            } else if let Some(m) = c.max_width.filter(|&v| v > 0) {
                width.min(m)
            } else {
                width
            };
            let alloc_h = if let Some(f) = c.fixed_height.filter(|&v| v > 0) {
                height.min(f)
            } else if let Some(m) = c.max_height.filter(|&v| v > 0) {
                height.min(m)
            } else {
                height
            };
            if let Some(child) = self.child.borrow().as_ref()
                && child.should_layout()
            {
                child.allocate(alloc_w.max(0), alloc_h.max(0), baseline, None);
            }
        }
    }
}

glib::wrapper! {
    /// Lightweight single-child GTK4 wrapper enforcing `min-*`, `max-*`, and `fixed-*`
    /// width/height constraints on any widget without animation overhead.
    pub struct LayoutBin(ObjectSubclass<imp::LayoutBin>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl LayoutBin {
    pub(crate) fn new(constraints: LayoutConstraints) -> Self {
        let obj: Self = glib::Object::builder().build();
        obj.imp().constraints.set(constraints);
        obj
    }

    pub(crate) fn set_child(&self, child: Option<&gtk4::Widget>) {
        if let Some(prev) = self.imp().child.borrow_mut().take() {
            prev.unparent();
        }
        if let Some(next) = child {
            next.set_parent(self);
            *self.imp().child.borrow_mut() = Some(next.clone());
        }
        self.queue_resize();
    }

    pub(crate) fn constraints(&self) -> LayoutConstraints {
        self.imp().constraints.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_min_max_and_fixed_axes_safely() {
        assert_eq!(clamp_axis(80, 120, None, None, Some(320)), (320, 320));
        assert_eq!(clamp_axis(40, 60, Some(100), None, None), (100, 100));
        assert_eq!(clamp_axis(80, 400, None, Some(200), None), (80, 200));
        // If min > max, min wins cleanly without invalid (min > nat).
        assert_eq!(clamp_axis(50, 80, Some(220), Some(150), None), (220, 220));
        assert_eq!(clamp_axis(500, 600, Some(100), Some(250), None), (250, 250));

        assert_eq!(clamp_for_size(-1, Some(300), Some(200)), 300);
        assert_eq!(clamp_for_size(500, None, Some(240)), 240);
        assert_eq!(clamp_for_size(120, None, Some(240)), 120);
        assert_eq!(clamp_for_size(120, None, None), 120);

        let c = LayoutConstraints {
            min_width: Some(100),
            max_width: Some(360),
            fixed_height: Some(48),
            ..LayoutConstraints::default()
        };
        assert!(!c.is_empty());
        assert_eq!(c.format_summary(), "min-w=100,max-w=360,fixed-h=48");
    }
}
