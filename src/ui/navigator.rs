use super::{workspace::Workspace, *};
use std::path::Path;

pub(super) fn basename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub(super) fn section(label: &'static str, cx: &App) -> Div {
    div()
        .px_3()
        .py_2()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(label)
}

pub(super) fn nav_row(id: impl Into<ElementId>, active: bool, cx: &App) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .w_full()
        .px_2()
        .h(px(30.))
        .min_w_0()
        .rounded_sm()
        .cursor_pointer()
        .text_size(px(13.))
        .when(active, |r| r.bg(cx.theme().list_active))
}

impl Workspace {
    pub(super) fn sidebar_width(&self, available: f32) -> f32 {
        if self.sidebar_open.unwrap_or(available >= 920.) {
            (available * 0.18).clamp(164., 220.)
        } else {
            0.
        }
    }

    pub(super) fn session_bar(&self, win: &Window, cx: &Context<Self>) -> AnyElement {
        let available = f32::from(win.viewport_size().width);
        let roots = self.tree.as_ref().map(|t| t.roots.clone()).or_else(|| {
            self.file.as_ref().map(|f| {
                if f.slots[0].name == f.slots[1].name && f.slots[0].root != f.slots[1].root {
                    f.slots.each_ref().map(|s| s.root.clone())
                } else {
                    f.slots.each_ref().map(|s| s.path())
                }
            })
        });
        let mut header = bar()
            .w_full()
            .h_full()
            .gap_2()
            .px_2()
            .child(button(
                "navigator",
                "Toggle sidebar (Ctrl+B)",
                true,
                false,
                Some(IconName::PanelLeft),
                false,
                cx.listener(move |w, _, _, cx| {
                    w.sidebar_open = Some(w.sidebar_width(available) == 0.);
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .child("LeanDiff"),
            );
        if let Some(paths) = roots
            && available >= 580.
        {
            header = header
                .child(div().mx_1().w(px(1.)).h(px(15.)).bg(cx.theme().border))
                .child(
                    Icon::new(if self.folder {
                        IconName::Folder
                    } else {
                        IconName::FileText
                    })
                    .small()
                    .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(px(13.))
                        .child(basename(&paths[0])),
                )
                .child(caption("↔"))
                .child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(px(13.))
                        .child(basename(&paths[1])),
                );
        }
        header = header
            .child(div().flex_1())
            .child(button(
                "undo-copy",
                "Undo change (Ctrl+Z)",
                !self.busy && self.edits.can_undo(),
                false,
                Some(IconName::Undo),
                false,
                cx.listener(|w, _, _, cx| w.undo(cx)),
            ))
            .when(self.edits.dirty(), |h| {
                h.child(
                    button(
                        "save-changes",
                        "Save changes (Ctrl+S)",
                        !self.busy,
                        false,
                        None,
                        false,
                        cx.listener(|w, _, _, cx| w.save(cx)),
                    )
                    .icon(Icon::default().data(include_bytes!("../../assets/save.svg"))),
                )
            })
            .when(
                !self.paths_open && (self.file.is_some() || self.tree.is_some()),
                |h| h.child(self.path_button(cx)),
            );
        if matches!(win.window_decorations(), Decorations::Client { .. }) {
            component::TitleBar::new().child(header).into_any_element()
        } else {
            div()
                .h(px(36.))
                .flex_shrink_0()
                .bg(cx.theme().group_box)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(header)
                .into_any_element()
        }
    }

    pub(super) fn navigator(&self, width: f32, cx: &Context<Self>) -> Div {
        let mut sessions = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .p_1()
            .child(section("COMPARISONS", cx));
        for (i, label, icon) in [
            (0, "Folder comparison", IconName::Folder),
            (1, "File comparison", IconName::FileText),
        ] {
            let desktop = self.desktop.clone();
            sessions = sessions.child(
                nav_row(("workspace", i), self.folder == (i == 0), cx)
                    .accessibility_label(label)
                    .child(Icon::new(icon).small())
                    .child(half().text_left().child(label))
                    .on_click(move |_, win, cx| {
                        let _ = desktop.update(cx, |d, cx| {
                            d.active = i;
                            let focus = d.workspaces[i].read(cx).focus.clone();
                            win.focus(&focus, cx);
                            cx.notify();
                        });
                    }),
            );
        }
        let mut panel = div()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(cx.theme().muted)
            .border_r_1()
            .border_color(cx.theme().border);
        if self.paths_open || (self.tree.is_none() && self.file.is_none()) {
            return panel.child(sessions);
        }
        if let Some(f) = &self.file {
            panel = panel
                .when(self.tree.is_some(), |p| p.child(self.file_explorer(cx)))
                .child(self.change_outline(f, cx));
        } else {
            panel = panel.child(self.folder_filters(cx));
        }
        panel.child(sessions.border_t_1().border_color(cx.theme().border))
    }
}
