use std::cell::RefCell;

use gtk4::glib;
use gtk4::prelude::*;

use crate::tray::{TrayHost, TrayItem, TrayMenuEntry};

struct ActiveTrayMenu {
    popover: glib::WeakRef<gtk4::Popover>,
    seeded_anchor: Option<(glib::WeakRef<gtk4::Widget>, bool)>,
}

thread_local! {
    static ACTIVE_TRAY_MENU: RefCell<Option<ActiveTrayMenu>> = const { RefCell::new(None) };
}

/// Displays a native GTK `Popover` for a `StatusNotifierItem` `DBusMenu` anchored to the
/// clicked declarative tray button.
pub(crate) fn show_tray_menu(
    anchor: &impl IsA<gtk4::Widget>,
    host: &TrayHost,
    item: &TrayItem,
    entries: &[TrayMenuEntry],
) {
    let anchor_widget: gtk4::Widget = anchor.clone().upcast();

    // Dismiss any previously open tray popover, carrying over any temporary focus seed
    // so rapid reopen / switching between tray icons restores focus cleanly on final close.
    let (prev_pop, inherited_seed) = ACTIVE_TRAY_MENU.with(|slot| {
        if let Some(prev) = slot.borrow_mut().take() {
            (prev.popover.upgrade(), prev.seeded_anchor)
        } else {
            (None, None)
        }
    });
    if let Some(pop) = prev_pop {
        pop.popdown();
    }

    let menu_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(2)
        .css_classes(["tray-menu-box"])
        .build();

    let popover = gtk4::Popover::builder()
        .has_arrow(false)
        .css_classes(["tray-popover"])
        .child(&menu_box)
        .build();
    popover.set_parent(&anchor_widget);

    for entry in entries {
        if entry.is_separator {
            let sep = gtk4::Separator::new(gtk4::Orientation::Horizontal);
            menu_box.append(&sep);
            continue;
        }
        let btn = gtk4::Button::builder()
            .label(&entry.label)
            .sensitive(entry.enabled)
            .can_focus(false)
            .focus_on_click(false)
            .css_classes(["tray-menu-item"])
            .build();
        if let Some(lbl) = btn.child().and_then(|w| w.downcast::<gtk4::Label>().ok()) {
            lbl.set_halign(gtk4::Align::Start);
            lbl.set_xalign(0.0);
        }
        let host_c = host.clone();
        let item_c = item.clone();
        let id = entry.id;
        let pop_c = popover.clone();
        btn.connect_clicked(move |_| {
            pop_c.popdown();
            host_c.click_menu_item(&item_c, id);
        });
        menu_box.append(&btn);
    }

    // GTK4 4.24 workaround: `gtk_popover_show()` calls `gtk_widget_is_ancestor(focus_widget, ...)`
    // without null-checking `focus_widget` when `autohide` is enabled on a window whose buttons
    // all have `can_focus = false` (so `root.focus()` is `None`). Temporarily seed focus onto
    // `anchor` while the popover is open, and restore it cleanly after closing.
    let seeded_anchor = if inherited_seed.is_some() {
        inherited_seed
    } else if let Some(root) = anchor_widget.root()
        && RootExt::focus(&root).is_none()
    {
        let was_focusable = anchor_widget.can_focus();
        if !was_focusable {
            anchor_widget.set_can_focus(true);
        }
        root.set_focus(Some(&anchor_widget));
        Some((anchor_widget.downgrade(), was_focusable))
    } else {
        None
    };

    ACTIVE_TRAY_MENU.with(|slot| {
        *slot.borrow_mut() = Some(ActiveTrayMenu {
            popover: popover.downgrade(),
            seeded_anchor,
        });
    });

    popover.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || {
            let restore_seed = ACTIVE_TRAY_MENU.with(|slot| {
                let mut guard = slot.borrow_mut();
                let is_current = guard
                    .as_ref()
                    .and_then(|act| act.popover.upgrade())
                    .is_some_and(|act_pop| act_pop == p);
                if is_current {
                    guard.take().and_then(|act| act.seeded_anchor)
                } else {
                    None
                }
            });
            if p.parent().is_some() {
                p.unparent();
            }
            if let Some((anchor_w, was_focusable)) = restore_seed
                && let Some(a) = anchor_w.upgrade()
            {
                if let Some(root) = a.root()
                    && RootExt::focus(&root).as_ref() == Some(&a)
                {
                    root.set_focus(None::<&gtk4::Widget>);
                }
                if !was_focusable {
                    a.set_can_focus(false);
                }
            }
        });
    });
    popover.popup();
}
