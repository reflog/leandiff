use super::{workspace::Workspace, *};
use crate::{
    fs::{Item, Kind},
    tree::{Status, status},
};
use gpui_kit::component::{
    input::Input,
    menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
};
use std::path::Path;

const FILTERS: [&str; 8] = [
    "Differences",
    "All entries",
    "Missing on right",
    "Missing on left",
    "Modified",
    "Identical",
    "Type conflict",
    "Special file",
];

fn size_label(item: &Item) -> String {
    match &item.kind {
        Kind::File { size, .. } => {
            let mut n = *size as f64;
            for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
                if n < 1024. || unit == "TiB" {
                    return if unit == "B" {
                        format!("{size} B")
                    } else {
                        format!("{n:.1} {unit}")
                    };
                }
                n /= 1024.;
            }
            unreachable!()
        }
        Kind::Folder => String::new(),
        Kind::Link(p) => format!("→ {}", p.display()),
        Kind::Special => "Special file".into(),
    }
}

impl Workspace {
    pub fn folder_key(&mut self, key: &str, mods: Modifiers, cx: &mut Context<Self>) -> bool {
        if self.tree.is_none() || self.busy || self.file.is_some() || mods.alt || mods.control {
            return false;
        }
        let pos = self
            .selected
            .as_ref()
            .and_then(|p| self.visible.iter().position(|v| v == p));
        match key {
            "down" | "up" if !self.visible.is_empty() => {
                let i = if key == "up" {
                    pos.unwrap_or(1).saturating_sub(1)
                } else {
                    pos.map_or(0, |i| (i + 1).min(self.visible.len() - 1))
                };
                self.selected = Some(self.visible[i].clone());
                self.folder_scroll
                    .scroll_to_item(i, ScrollStrategy::Nearest);
            }
            "enter" if pos.is_some() => self.inspect(&self.visible[pos.unwrap()].clone(), cx),
            "right" | "left" if pos.is_some() => {
                let name = self.visible[pos.unwrap()].clone();
                if key == "right" {
                    self.expanded.insert(name);
                } else {
                    self.expanded.remove(&name);
                }
                self.refresh_visible(cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub fn refresh_visible(&mut self, cx: &gpui::App) {
        if let Some(tree) = &self.tree {
            self.visible = tree.visible(
                FILTERS[self.filter],
                self.query.read(cx).value().as_str(),
                &self.expanded,
                &self.filters,
            );
        }
    }

    fn tree_row(&self, index: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let name = &self.visible[index];
        let tree = self.tree.as_ref().unwrap();
        let entry = &tree.entries[name];
        let state = status(entry);
        let changes = tree.changes.get(name).copied().unwrap_or(0);
        let folder = entry.iter().flatten().any(|i| i.kind == Kind::Folder);
        let selected = self.selected.as_ref() == Some(name);

        let side = |i: usize| {
            let missing = entry[i].is_none();
            let item = entry[i].as_ref().or(entry[1 - i].as_ref()).unwrap();
            let folder = item.kind == Kind::Folder;
            let expanded = self.expanded.contains(name) || !self.query.read(cx).value().is_empty();
            bar()
                .flex_1()
                .min_w_0()
                .h_full()
                .px_2()
                .pl(px(8.
                    + 14.
                        * name.components().count().saturating_sub(1).min(12)
                            as f32))
                .when(missing, |s| s.text_color(cx.theme().muted_foreground))
                .child(div().w(px(11.)).text_xs().child(if folder {
                    if expanded { "▾" } else { "▸" }
                } else {
                    ""
                }))
                .child(
                    div()
                        .text_color(if folder {
                            cx.theme().primary
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(
                            Icon::new(if folder {
                                IconName::Folder
                            } else {
                                IconName::File
                            })
                            .small(),
                        ),
                )
                .child(
                    half()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .when(missing, |d| d.line_through())
                        .child(
                            tree.actual_name(name, i)
                                .file_name()
                                .unwrap()
                                .display()
                                .to_string(),
                        ),
                )
                .when(self.edits.modified(&tree.slots(name)[i]), |s| {
                    s.child(caption("● Modified").text_color(cx.theme().primary))
                })
                .when(!missing, |s| s.child(caption(size_label(item))))
        };
        let mut label = state.label().to_string();
        if state == Status::Folder {
            label = match changes {
                0 => "Identical".into(),
                1 => "1 change".into(),
                n => format!("{n} changes"),
            };
        }
        let color = match state {
            Status::Modified => cx.theme().primary,
            Status::LeftOnly => side_color(0, cx),
            Status::RightOnly => side_color(1, cx),
            Status::Conflict | Status::Special => cx.theme().danger,
            _ if changes > 0 => cx.theme().foreground,
            _ => cx.theme().muted_foreground,
        };
        let clicked = name.clone();
        let context = name.clone();
        let arrow_path = name.clone();
        let accessible = if entry[0].is_none() {
            format!("{}, missing on left", name.display())
        } else if entry[1].is_none() {
            format!("{}, missing on right", name.display())
        } else {
            name.display().to_string()
        };
        let hover = cx.theme().list_hover;
        let mut row = bar()
            .id(("entry", index))
            .aria_label(accessible)
            .gap_0()
            .w_full()
            .h(px(30.))
            .text_sm()
            .border_b_1()
            .border_color(cx.theme().table_row_border)
            .bg(if selected {
                cx.theme().list_active
            } else {
                cx.theme().colors.list
            })
            .cursor_pointer()
            .hover(move |r| r.bg(hover))
            .on_click(cx.listener(move |w, e: &ClickEvent, win, cx| {
                win.focus(&w.focus, cx);
                w.selected = Some(clicked.clone());
                if e.click_count() >= 2 {
                    w.inspect(&clicked, cx);
                }
                cx.notify();
            }));
        let workspace = cx.weak_entity();
        let noun = match &entry.iter().flatten().next().unwrap().kind {
            Kind::Folder => "folder",
            Kind::Link(_) => "link",
            _ => "file",
        };
        let enabled = entry.each_ref().map(|side| {
            side.is_some() && !self.busy && !matches!(state, Status::Special | Status::Conflict)
        });
        let left = side(0);
        if folder {
            row = row.child(left.id(("expand", index)).on_click(cx.listener(
                move |w, _, _, cx| {
                    cx.stop_propagation();
                    w.selected = Some(arrow_path.clone());
                    w.inspect(&arrow_path, cx);
                },
            )));
        } else {
            row = row.child(left);
        }
        row.child(
            div()
                .w(px(132.))
                .text_center()
                .text_xs()
                .text_color(color)
                .child(label),
        )
        .child(side(1))
        .context_menu(move |mut menu, _, cx| {
            let _ = workspace.update(cx, |w, cx| {
                w.selected = Some(context.clone());
                cx.notify();
            });
            for src in [1, 0] {
                let workspace = workspace.clone();
                let path = context.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!(
                        "Copy {noun} to {} (Alt+{})",
                        ["right", "left"][src],
                        ["Right", "Left"][src]
                    ))
                    .icon([IconName::ArrowRight, IconName::ArrowLeft][src].clone())
                    .disabled(!enabled[src])
                    .on_click(move |_, _, cx| {
                        let _ = workspace.update(cx, |w, cx| w.copy_entry(path.clone(), src, cx));
                    }),
                );
            }
            menu
        })
    }

    fn file_filters(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        use component::{checkbox::Checkbox, popover::Popover};
        let mut content = div().flex().flex_col().w(px(224.)).p_2();
        let options = self.filters;
        for (group, title, labels) in [
            (0, "File Status", &["Same", "New", "Modified"][..]),
            (
                1,
                "Filename",
                &[
                    "Backups",
                    "OS-Specific Metadata",
                    "Version Control",
                    "Binaries",
                    "Media",
                ][..],
            ),
            (
                2,
                "Path Matching",
                &["Ignore Filename Case", "Normalize Unicode Paths"][..],
            ),
        ] {
            content = content.child(navigator::section(title, cx));
            for (i, &label) in labels.iter().enumerate() {
                let checked = match group {
                    0 => options.status[i],
                    1 => options.names[i],
                    _ => [options.matching.ignore_case, options.matching.normalize][i],
                };
                content = content.child(
                    Checkbox::new(label)
                        .label(label)
                        .checked(checked)
                        .disabled(self.busy)
                        .flex_row_reverse()
                        .justify_between()
                        .small()
                        .w_full()
                        .px_2()
                        .py_1()
                        .on_click(cx.listener(move |w, checked: &bool, _, cx| {
                            match group {
                                0 => w.filters.status[i] = *checked,
                                1 => w.filters.names[i] = *checked,
                                _ => {
                                    let mut matching = w.filters.matching;
                                    if i == 0 {
                                        matching.ignore_case = *checked;
                                    } else {
                                        matching.normalize = *checked;
                                    }
                                    w.set_matching(matching, cx);
                                    return;
                                }
                            }
                            w.refresh_visible(cx);
                            cx.notify();
                        })),
                );
            }
        }
        Popover::new("folder-file-filters")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("file-filters")
                    .small()
                    .ghost()
                    .label("File Filters")
                    .dropdown_caret(true),
            )
            .child(
                content.child(
                    self.gitignore_toggle(cx)
                        .flex_row_reverse()
                        .justify_between()
                        .w_full()
                        .px_2()
                        .py_1(),
                ),
            )
    }

    fn filter_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let active = self.filter;
        let workspace = cx.weak_entity();
        Button::new("filter")
            .small()
            .label(FILTERS[active])
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (i, label) in FILTERS.iter().enumerate() {
                    let workspace = workspace.clone();
                    menu = menu.item(PopupMenuItem::new(*label).checked(i == active).on_click(
                        move |_, window, cx| {
                            let _ = workspace.update(cx, |w, cx| {
                                w.filter = i;
                                w.refresh_visible(cx);
                                window.focus(&w.focus, cx);
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            })
    }

    pub(super) fn file_explorer(&self, cx: &Context<Self>) -> Div {
        let height = (self.visible.len().min(9) * 28) as f32;
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .max_h(relative(0.45))
            .child(navigator::section("COMPARED FILES", cx))
            .child(
                uniform_list(
                    "explorer-files",
                    self.visible.len(),
                    cx.processor(|w, visible: std::ops::Range<usize>, _, cx| {
                        let Some(tree) = &w.tree else {
                            return Vec::new();
                        };
                        visible
                            .filter_map(|index| {
                                let path = w.visible.get(index)?.clone();
                                let entry = &tree.entries[&path];
                                let folder = entry.iter().flatten().any(|i| i.kind == Kind::Folder);
                                let icon = match (folder, w.expanded.contains(&path)) {
                                    (true, true) => IconName::FolderOpen,
                                    (true, false) => IconName::Folder,
                                    _ => IconName::FileText,
                                };
                                let color = match status(entry) {
                                    Status::LeftOnly => side_color(0, cx),
                                    Status::RightOnly => side_color(1, cx),
                                    Status::Modified => cx.theme().primary,
                                    _ => cx.theme().muted_foreground,
                                };
                                let active = w
                                    .file
                                    .as_ref()
                                    .is_some_and(|f| f.slots[0].name == tree.actual_name(&path, 0));
                                Some(
                                    navigator::nav_row(("explorer", index), active, cx)
                                        .h(px(28.))
                                        .pl(px(8.
                                            + 10.
                                                * path.components().count().saturating_sub(1).min(8)
                                                    as f32))
                                        .accessibility_label(path.display().to_string())
                                        .child(Icon::new(icon).small().text_color(color))
                                        .child(
                                            half()
                                                .text_ellipsis()
                                                .child(navigator::basename(&path)),
                                        )
                                        .on_click(cx.listener(move |w, _, win, cx| {
                                            if w.busy {
                                                return;
                                            }
                                            win.focus(&w.focus, cx);
                                            w.selected = Some(path.clone());
                                            w.inspect(&path, cx);
                                        })),
                                )
                            })
                            .collect()
                    }),
                )
                .w_full()
                .min_h_0()
                .h(px(height)),
            )
    }

    pub(super) fn folder_filters(&self, cx: &Context<Self>) -> Div {
        let mut panel = div()
            .id("entry-filters")
            .overflow_y_scroll()
            .min_h_0()
            .flex()
            .flex_col()
            .child(navigator::section("SHOW ENTRIES", cx));
        for (i, label) in FILTERS.iter().enumerate() {
            let color = match i {
                2 => side_color(0, cx),
                3 => side_color(1, cx),
                4 => cx.theme().primary,
                _ => cx.theme().muted_foreground,
            };
            panel = panel.child(
                navigator::nav_row(("entry-filter", i), self.filter == i, cx)
                    .accessibility_label(*label)
                    .child(div().size(px(6.)).mx_1().rounded_full().bg(color))
                    .child(half().text_left().child(*label))
                    .when(self.filter == i, |d| {
                        d.child(Icon::new(IconName::Check).xsmall())
                    })
                    .on_click(cx.listener(move |w, _, win, cx| {
                        w.filter = i;
                        w.refresh_visible(cx);
                        win.focus(&w.focus, cx);
                        cx.notify();
                    })),
            );
        }
        div().flex_1().min_h_0().child(panel)
    }

    pub fn folder_panel(&self, docked: bool, cx: &Context<Self>) -> Div {
        let t = self.tree.as_ref().unwrap();
        let changes = t.changes.get(Path::new("")).copied().unwrap_or(0);
        let mut panel = div().flex_1().min_h_0().flex().flex_col().child(
            bar()
                .px_3()
                .h(px(38.))
                .bg(cx.theme().muted)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Folder contents"),
                )
                .when(self.forward.is_some(), |b| {
                    b.child(self.history_button(true, cx))
                })
                .child(caption(format!(
                    "{changes} differing {}",
                    if changes == 1 { "entry" } else { "entries" }
                )))
                .child(div().flex_1())
                .child(
                    div().w(px(180.)).child(
                        Input::new(&self.query)
                            .small()
                            .prefix(IconName::Search)
                            .cleanable(true),
                    ),
                )
                .when(!docked, |d| d.child(self.filter_menu(cx)))
                .child(self.file_filters(cx)),
        );
        let heading = |i: usize| {
            let root = &t.roots[i];
            let full_path = root.display().to_string();
            let name = root
                .file_name()
                .unwrap_or(root.as_os_str())
                .to_string_lossy()
                .into_owned();
            bar()
                .id(("folder-heading", i))
                .tooltip(move |win, cx| {
                    component::tooltip::Tooltip::new(full_path.clone()).build(win, cx)
                })
                .flex_1()
                .min_w_0()
                .px_2()
                .child(
                    Icon::new(IconName::FolderOpen)
                        .small()
                        .text_color(side_color(i, cx)),
                )
                .child(caption(["Left", "Right"][i]))
                .child(
                    half()
                        .text_ellipsis()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(caption("Size"))
        };
        panel = panel.child(
            bar()
                .h(px(36.))
                .gap_0()
                .bg(cx.theme().table_head)
                .border_b_1()
                .border_color(cx.theme().border)
                .text_sm()
                .child(heading(0))
                .child(div().w(px(132.)).text_center().child(caption("Status")))
                .child(heading(1)),
        );
        if self.visible.is_empty() {
            let label = if t.entries.is_empty() {
                "Both folders are empty"
            } else if changes == 0 && self.filter == 0 {
                "Folders are identical"
            } else {
                "No matching entries"
            };
            return panel.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(caption(label)),
            );
        }
        panel.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "tree",
                        self.visible.len(),
                        cx.processor(|w, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter(|&i| i < w.visible.len())
                                .map(|i| w.tree_row(i, cx))
                                .collect()
                        }),
                    )
                    .track_scroll(&self.folder_scroll)
                    .size_full(),
                )
                .child(component::scroll::Scrollbar::vertical(&self.folder_scroll)),
        )
    }
}
