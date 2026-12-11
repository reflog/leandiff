use super::{
    code::{CodeStyle, code_text, inline_marks},
    layout::Layout,
    workspace::Workspace,
    *,
};
use crate::diff::{Diff, FileView};
use gpui_kit::component::{scroll::Scrollbar, tooltip::Tooltip};
const OVERVIEW_WIDTH: f32 = 14.;
const COPY_GUTTER: f32 = 28.;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use std::{cell::Cell, rc::Rc};

pub struct Viewer {
    semantic: bool,
    context: Option<usize>,
    inline: usize,
    unified: bool,
    wrap: bool,
    whitespace: bool,
    pub depth: usize,
    pub(super) layout: Layout,
    font_id: Option<FontId>,
    columns: [usize; 2],
    horizontal: usize,
    current: Option<usize>,
    scroll: UniformListScrollHandle,
    split: f32,
    left_width: f32,
    gutter_width: f32,
    row_height: f32,
    dragging: bool,
    pub selection: Option<(usize, usize, usize)>,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            semantic: true,
            context: None,
            inline: 0,
            unified: false,
            wrap: true,
            whitespace: false,
            depth: 256,
            layout: Default::default(),
            font_id: None,
            columns: [0; 2],
            horizontal: 0,
            current: None,
            scroll: Default::default(),
            selection: None,
            split: 0.5,
            left_width: 0.,
            gutter_width: 35.,
            row_height: 22.,
            dragging: false,
        }
    }
}

impl Viewer {
    pub fn reset_layout(&mut self) {
        self.columns = [0; 2];
        self.current = None;
        self.horizontal = 0;
        self.selection = None;
    }
    fn is_semantic(&self, f: &FileView) -> bool {
        self.semantic && f.semantic.is_some()
    }
    fn diff<'a>(&self, f: &'a FileView) -> &'a Diff {
        if self.is_semantic(f) {
            f.semantic.as_ref().unwrap()
        } else {
            &f.text
        }
    }
    pub(super) fn jump(&mut self, next: bool) {
        let n = self.layout.jumps.len();
        if n > 0 {
            let i = match self.current {
                Some(i) if next => (i + 1) % n,
                Some(i) => (i + n - 1) % n,
                None if next => 0,
                None => n - 1,
            };
            self.go_to(i);
        }
    }
    fn go_to(&mut self, index: usize) {
        if let Some(&row) = self.layout.jumps.get(index) {
            self.current = Some(index);
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
    }
}

fn view_setting(
    workspace: &WeakEntity<Workspace>,
    label: &'static str,
    checked: bool,
    apply: impl Fn(&mut Viewer) + 'static,
) -> PopupMenuItem {
    let workspace = workspace.clone();
    PopupMenuItem::new(label)
        .checked(checked)
        .on_click(move |_, _, cx| {
            let _ = workspace.update(cx, |w, cx| {
                apply(&mut w.viewer);
                w.viewer.reset_layout();
                cx.notify();
            });
        })
}

impl Workspace {
    pub(super) fn copy_toward(&mut self, dst: usize, cx: &mut Context<Self>) {
        let src = 1 - dst;
        if self.busy || self.paths_open {
            return;
        }
        if let Some(file) = &self.file {
            if file.docs[src].item.is_none() || file.equal() {
                return;
            }
            let hunk = if file.bytes || file.docs[dst].item.is_none() {
                None
            } else {
                let diff = self.viewer.diff(file);
                let Some((_, hunk)) = diff.hunks.get(self.viewer.current.unwrap_or(0)) else {
                    return;
                };
                Some(hunk.clone())
            };
            self.copy_file(src, hunk, cx);
        } else if let Some(path) = self.selected.clone()
            && self.visible.contains(&path)
        {
            self.copy_entry(path, src, cx);
        }
    }

    pub(super) fn change_outline(&self, file: &FileView, cx: &Context<Self>) -> Div {
        let count = self.viewer.diff(file).hunks.len();
        let panel = div()
            .min_h_0()
            .flex_1()
            .flex()
            .flex_col()
            .child(navigator::section("CHANGE OUTLINE", cx));
        if count == 0 {
            return panel.child(div().px_3().child(caption(if file.bytes {
                "Byte comparison"
            } else {
                "No changes"
            })));
        }
        panel.child(
            uniform_list(
                "change-list",
                count,
                cx.processor(|w, visible: std::ops::Range<usize>, _, cx| {
                    let Some(file) = &w.file else {
                        return Vec::new();
                    };
                    let hunks = &w.viewer.diff(file).hunks;
                    visible
                        .filter_map(|index| {
                            let (_, ranges) = hunks.get(index)?;
                            let side = usize::from(!ranges[1].is_empty());
                            let r = &ranges[side];
                            let label = if r.len() == 1 {
                                format!("Line {}", r.start + 1)
                            } else {
                                format!("Lines {}–{}", r.start + 1, r.end)
                            };
                            let (kind, color) = if ranges[0].is_empty() {
                                ("Addition", side_color(1, cx))
                            } else if ranges[1].is_empty() {
                                ("Deletion", side_color(0, cx))
                            } else {
                                ("Modification", cx.theme().primary)
                            };
                            let snippet = file.docs[side]
                                .line(r.start)
                                .trim()
                                .chars()
                                .take(64)
                                .collect::<String>();
                            Some(
                                navigator::nav_row(
                                    ("hunk", index),
                                    w.viewer.current == Some(index),
                                    cx,
                                )
                                .h(px(46.))
                                .accessibility_label(format!("{kind}, {label}"))
                                .child(div().w(px(3.)).h(px(23.)).rounded_sm().bg(color))
                                .child(
                                    half()
                                        .text_left()
                                        .child(div().font_weight(FontWeight::MEDIUM).child(label))
                                        .child(
                                            caption(if snippet.is_empty() {
                                                kind.into()
                                            } else {
                                                snippet
                                            })
                                            .text_ellipsis()
                                            .whitespace_nowrap(),
                                        ),
                                )
                                .on_click(cx.listener(
                                    move |w, _, win, cx| {
                                        w.viewer.go_to(index);
                                        win.focus(&w.focus, cx);
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .collect()
                }),
            )
            .w_full()
            .flex_1()
            .min_h_0(),
        )
    }

    fn file_row(&self, i: usize, cx: &Context<Self>) -> Div {
        let f = self.file.as_ref().unwrap();
        let v = &self.viewer;
        let display = &v.layout.rows[i];
        let theme = themes::current(cx);
        let height = px(cx.global::<fonts::CodeFont>().row_height());
        let row = bar()
            .gap_0()
            .h(height)
            .line_height(height)
            .w_full()
            .text_color(theme.foreground);
        if display.folded > 0 {
            return row
                .justify_center()
                .bg(theme.muted)
                .child(caption(format!("{} unchanged lines", display.folded)));
        }
        let diff = v.diff(f);
        let source = &diff.rows[display.source];
        let row = row.when(source.changed, |row| {
            let hunk = diff
                .hunks
                .partition_point(|(start, _)| *start <= display.source)
                - 1;
            row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |w, _, win, cx| {
                    w.viewer.current = Some(hunk);
                    win.focus(&w.focus, cx);
                    cx.notify();
                }),
            )
        });
        let semantic = v.is_semantic(f);
        let unified = !semantic && v.unified;
        let inline;
        let marks = if semantic {
            &source.marks
        } else {
            inline = inline_marks(source, &f.docs, v.inline);
            &inline
        };
        let arrow = |src: usize| {
            let mut rail = div()
                .flex()
                .w(px(COPY_GUTTER))
                .flex_shrink_0()
                .h_full()
                .items_center()
                .justify_center();
            if let Some(h) = display.hunk {
                let hunk = diff.hunks[h].1.clone();
                let title = format!(
                    "Copy difference {} to {} (Alt+{})",
                    h + 1,
                    ["right", "left"][src],
                    ["Right", "Left"][src]
                );
                rail = rail.child(
                    button(
                        (["copy-right", "copy-left"][src], i),
                        title,
                        !self.busy && f.docs[src].item.is_some(),
                        false,
                        Some([IconName::ArrowRight, IconName::ArrowLeft][src].clone()),
                        false,
                        cx.listener(move |w, _, _, cx| w.copy_file(src, Some(hunk.clone()), cx)),
                    )
                    .h(px(20.))
                    .w(px(20.))
                    .px_0()
                    .xsmall()
                    .text_color(theme.primary),
                );
            }
            rail
        };
        let cell = |s: usize| {
            let mut cell = bar().gap_0().min_w_0().h_full().overflow_hidden();
            cell = if s == 0 && !unified {
                cell.flex_shrink_0()
                    .w(px((v.left_width - COPY_GUTTER).max(0.)))
            } else {
                cell.flex_1()
            };
            let Some(seg) = &display.sides[s] else {
                return cell.bg(pattern_slash(theme.border.opacity(0.55), 1., 6.));
            };
            let changed = source.changed;
            let selected = v.current.is_some_and(|i| {
                let (_, range) = &diff.hunks[i];
                range[s].contains(&seg.line)
            });
            let sign = if changed && seg.range.start == 0 {
                ["−", "+"][s]
            } else {
                " "
            };
            let number = if seg.range.start == 0 {
                (seg.line + 1).to_string()
            } else {
                String::new()
            };
            cell = cell
                .bg(if changed {
                    theme
                        .background
                        .blend(diff_color(s, theme).opacity(if selected { 0.24 } else { 0.16 }))
                } else {
                    theme.background
                })
                .child(
                    div()
                        .w(px(v.gutter_width))
                        .flex_shrink_0()
                        .text_right()
                        .pr_2()
                        .whitespace_nowrap()
                        .text_size(px(f32::from(cx.global::<fonts::CodeFont>().size) - 2.))
                        .font_family(cx.global::<fonts::CodeFont>().family(cx))
                        .text_color(if changed {
                            diff_color(s, theme)
                        } else {
                            theme.muted_foreground
                        })
                        .child(number),
                )
                .child(
                    div()
                        .w(px(16.))
                        .flex_shrink_0()
                        .text_color(diff_color(s, theme))
                        .child(sign),
                );
            cell.child(code_text(
                self,
                &f.docs[s],
                seg,
                s,
                CodeStyle {
                    marks: &marks[s],
                    whitespace: semantic && v.whitespace,
                    skip: v.horizontal,
                    columns: v.columns[s],
                },
                cx,
            ))
        };
        if unified {
            let s = usize::from(display.sides[1].is_some());
            row.child(arrow(0)).child(cell(s)).child(arrow(1))
        } else {
            row.child(cell(0))
                .child(arrow(1))
                .child(arrow(0))
                .child(cell(1))
        }
    }

    fn view_menu(&self, f: &FileView, wide: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let v = &self.viewer;
        let semantic = v.is_semantic(f);
        let has_semantic = f.semantic.is_some();
        let show_depth = semantic || f.note.contains("NestingLimit");
        let (context, depth, inline, unified, wrap, whitespace) = (
            v.context,
            v.depth,
            v.inline,
            v.unified,
            v.wrap,
            v.whitespace,
        );
        let workspace = cx.weak_entity();
        Button::new("options")
            .ghost()
            .small()
            .icon(IconName::Settings2)
            .accessibility_label("View options")
            .tooltip("View options")
            .when(wide, |b| b.label("View"))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, win, cx| {
                if has_semantic {
                    for (method, label) in [(true, "Structural diff"), (false, "Text diff")] {
                        menu = menu.item(view_setting(
                            &workspace,
                            label,
                            semantic == method,
                            move |v| v.semantic = method,
                        ));
                    }
                    menu = menu.separator();
                }
                let target = workspace.clone();
                menu = menu.submenu("Context lines", win, cx, move |mut menu, _, _| {
                    for (n, label) in [(Some(3), "3 lines"), (Some(10), "10 lines")] {
                        menu = menu.item(view_setting(&target, label, context == n, move |v| {
                            v.context = n
                        }));
                    }
                    menu
                });
                menu = fonts::menus(menu, &workspace, win, cx);
                menu = themes::menu(menu, &workspace, win, cx);
                if show_depth {
                    let target = workspace.clone();
                    menu = menu.submenu("Max syntax depth", win, cx, move |mut menu, _, _| {
                        for n in [64, 128, 256] {
                            let target = target.clone();
                            menu = menu.item(
                                PopupMenuItem::new(n.to_string())
                                    .checked(depth == n)
                                    .on_click(move |_, _, cx| {
                                        let _ = target.update(cx, |w, cx| {
                                            if w.busy || w.viewer.depth == n {
                                                return;
                                            }
                                            if let Some(f) = &w.file {
                                                w.viewer.depth = n;
                                                w.open_file(
                                                    f.slots.clone(),
                                                    f.docs.each_ref().map(|d| d.item.is_some()),
                                                    cx,
                                                );
                                            }
                                        });
                                    }),
                            );
                        }
                        menu
                    });
                }
                menu = menu.item(view_setting(&workspace, "Wrap lines", wrap, |v| {
                    v.wrap = !v.wrap
                }));
                if semantic {
                    return menu.item(view_setting(
                        &workspace,
                        "Show whitespace",
                        whitespace,
                        |v| v.whitespace = !v.whitespace,
                    ));
                }
                let target = workspace.clone();
                menu.submenu("Highlight changes", win, cx, move |mut menu, _, _| {
                    for (i, label) in ["Words", "Characters", "Whole lines"]
                        .into_iter()
                        .enumerate()
                    {
                        menu = menu.item(view_setting(&target, label, inline == i, move |v| {
                            v.inline = i
                        }));
                    }
                    menu
                })
                .separator()
                .item(view_setting(&workspace, "Unified layout", unified, |v| {
                    v.unified = !v.unified
                }))
            })
    }

    fn overview(&self, cx: &Context<Self>) -> Stateful<Div> {
        let v = &self.viewer;
        let rows = v.layout.rows.len().max(1);
        let row_height = cx.global::<fonts::CodeFont>().row_height();
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let painted = bounds.clone();
        let bands = v.layout.change_bands.clone();
        let scroll = v.scroll.clone();
        let colors = [side_color(0, cx), side_color(1, cx)];
        let frame = cx.theme().muted_foreground.opacity(0.65);
        div()
            .id("change-overview")
            .aria_label("Change overview")
            .w(px(OVERVIEW_WIDTH))
            .h_full()
            .bg(cx.theme().muted)
            .cursor_pointer()
            .child(
                canvas(
                    move |b, _, _| painted.set(b),
                    move |b, _, win, _| {
                        let lane = (b.size.width - px(3.)) * 0.5;
                        for (s, ranges) in bands.iter().enumerate() {
                            for range in ranges {
                                let y = b.size.height * (range.start as f32 / rows as f32);
                                let h = (b.size.height * (range.len() as f32 / rows as f32))
                                    .max(px(2.));
                                win.paint_quad(fill(
                                    Bounds::new(
                                        point(
                                            b.origin.x + px(1.) + (lane + px(1.)) * s as f32,
                                            b.origin.y + y,
                                        ),
                                        size(lane, h),
                                    ),
                                    colors[s].opacity(0.82),
                                ));
                            }
                        }
                        let content = px(row_height * rows as f32);
                        if b.size.height < content {
                            let scale = b.size.height / content;
                            let offset = -scroll.0.borrow().base_handle.offset().y;
                            win.paint_quad(outline(
                                Bounds::new(
                                    point(b.origin.x, b.origin.y + offset * scale),
                                    size(b.size.width, (b.size.height * scale).max(px(3.))),
                                ),
                                frame,
                                BorderStyle::Solid,
                            ));
                        }
                    },
                )
                .size_full(),
            )
            .on_click(cx.listener(move |w, e: &ClickEvent, _, cx| {
                let b = bounds.get();
                if b.size.height > px(0.) {
                    let frac = (e.position().y - b.origin.y) / b.size.height;
                    w.viewer.scroll.scroll_to_item(
                        ((rows as f32 * frac) as usize).min(rows - 1),
                        ScrollStrategy::Center,
                    );
                    cx.notify();
                }
            }))
    }

    pub fn file_panel(
        &mut self,
        available: f32,
        dock_width: f32,
        win: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let f = self.file.as_ref().unwrap();
        let semantic = self.viewer.is_semantic(f);
        let unified = !semantic && self.viewer.unified;
        let width = (available - OVERVIEW_WIDTH).max(1.);
        self.viewer.left_width = (width
            * if semantic || unified {
                0.5
            } else {
                self.viewer.split
            })
        .round();
        let widths = if unified {
            [width; 2]
        } else {
            [self.viewer.left_width, width - self.viewer.left_width]
        };
        let prefs = cx.global::<fonts::CodeFont>();
        let row_height = prefs.row_height();
        let font = win.text_system().resolve_font(&font(prefs.family(cx)));
        let char_width = f32::from(win.text_system().layout_width(
            font,
            px(f32::from(prefs.size)),
            ' ',
        ))
        .max(1.);
        let digits = f
            .docs
            .iter()
            .map(|d| d.lines())
            .max()
            .unwrap_or(1)
            .max(1)
            .ilog10()
            + 1;
        let number_width = f32::from(win.text_system().layout_width(
            font,
            px(f32::from(prefs.size) - 2.),
            '0',
        ));
        self.viewer.gutter_width = (number_width * digits as f32 + 10.).ceil().max(35.);
        let chrome = self.viewer.gutter_width + 19. + COPY_GUTTER * if unified { 2. } else { 1. };
        let columns = widths.map(|w| ((w - chrome) / char_width).max(4.) as usize);
        if columns != self.viewer.columns
            || row_height != self.viewer.row_height
            || self.viewer.font_id != Some(font)
        {
            let v = &mut self.viewer;
            let top = -f32::from(v.scroll.0.borrow().base_handle.offset().y);
            let anchor = v
                .layout
                .rows
                .get((top / v.row_height) as usize)
                .filter(|_| v.columns != [0; 2])
                .map(|r| r.source);
            v.row_height = row_height;
            v.columns = columns;
            v.font_id = Some(font);
            let advances = if prefs.monospaced() {
                Default::default()
            } else {
                layout::GlyphWidths::measure(f, |ch| {
                    f32::from(
                        win.text_system()
                            .layout_width(font, px(f32::from(prefs.size)), ch),
                    ) / char_width
                })
            };
            v.layout = Layout::build(f, v.diff(f), v.context, columns, v.wrap, unified, advances);
            if let Some(source) = anchor
                && let Some(index) = v.layout.rows.iter().position(|row| row.source == source)
            {
                v.scroll.scroll_to_item_strict(index, ScrollStrategy::Top);
            }
            v.horizontal = v.horizontal.min(
                v.layout
                    .max_columns
                    .saturating_sub(columns[0].min(columns[1])),
            );
        }
        let v = &self.viewer;
        let diff = v.diff(f);
        let count = diff.hunks.len();
        let summary = if f.bytes {
            if f.equal() {
                "Byte-identical files".into()
            } else {
                "Contents differ".into()
            }
        } else if count == 0 {
            "No changes".into()
        } else if let Some(i) = v.current {
            format!("Change {} of {count}", i + 1)
        } else {
            format!("{count} {}", if count == 1 { "change" } else { "changes" })
        };
        let wide = width >= 660.;
        let mut toolbar = bar()
            .h(px(38.))
            .px_3()
            .flex_shrink_0()
            .bg(cx.theme().muted)
            .border_b_1()
            .border_color(cx.theme().border)
            .when(self.tree.is_some(), |b| {
                b.child(self.history_button(false, cx))
            })
            .when(!f.bytes, |b| {
                let choices = [None, Some(0), v.context.filter(|&n| n > 0).or(Some(3))];
                let selected = match v.context {
                    None => 0,
                    Some(0) => 1,
                    Some(_) => 2,
                };
                let tabs = component::tab::TabBar::new("line-filter")
                    .small()
                    .segmented()
                    .child("All lines")
                    .child("Differences")
                    .child("Context")
                    .selected_index(selected)
                    .on_click(cx.listener(move |w, &index, _, cx| {
                        w.viewer.context = choices[index];
                        w.viewer.reset_layout();
                        cx.notify();
                    }));
                b.child(div().flex_shrink_0().child(tabs))
            })
            .child(div().flex_1())
            .child(caption(summary).text_ellipsis().whitespace_nowrap());
        if !f.bytes {
            for (next, label, glyph) in [
                (false, "Previous change", IconName::ChevronUp),
                (true, "Next change", IconName::ChevronDown),
            ] {
                toolbar = toolbar.child(button(
                    label,
                    label,
                    count > 0,
                    false,
                    Some(glyph),
                    false,
                    cx.listener(move |w, _, _, cx| {
                        w.viewer.jump(next);
                        cx.notify();
                    }),
                ));
            }
            toolbar = toolbar.child(self.view_menu(f, wide, cx));
        }
        let mut panel = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(move |w, e: &MouseMoveEvent, _, cx| {
                if w.viewer.dragging {
                    w.viewer.dragging = e.pressed_button == Some(MouseButton::Left);
                    if w.viewer.dragging {
                        w.viewer.split =
                            ((f32::from(e.position.x) - dock_width) / width).clamp(0.18, 0.82);
                    }
                    cx.notify();
                }
            }))
            .child(toolbar);
        if !f.note.is_empty() {
            panel = panel.child(div().px_3().py_1().child(caption(f.note.clone())));
        }
        let mut header = bar()
            .gap_0()
            .bg(cx.theme().muted)
            .border_b_1()
            .border_color(cx.theme().border);
        for s in 0..2 {
            let present = f.docs[s].item.is_some();
            let path = if present {
                f.slots[s].path().display().to_string()
            } else {
                "Absent".into()
            };
            let src = 1 - s;
            let label = ["Copy all left", "Copy all right"][s];
            let copy = || {
                div()
                    .w(px(COPY_GUTTER))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        button(
                            label,
                            label,
                            f.docs[src].item.is_some() && !f.equal() && !self.busy,
                            false,
                            Some([IconName::ArrowLeft, IconName::ArrowRight][s].clone()),
                            false,
                            cx.listener(move |w, _, _, cx| w.copy_file(src, None, cx)),
                        )
                        .w(px(24.))
                        .px_0(),
                    )
            };
            let slot = &f.slots[s];
            let short_root = navigator::basename(&slot.root);
            let name = navigator::basename(&slot.name);
            let parent = slot
                .name
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| format!("{short_root}  ›  {}", p.display()))
                .unwrap_or(short_root);
            let color = side_color(s, cx);
            let total: usize = diff.hunks.iter().map(|(_, pair)| pair[s].len()).sum();
            let tab = bar()
                .min_w_0()
                .h_full()
                .gap_2()
                .px_3()
                .bg(cx.theme().background)
                .border_t_2()
                .border_color(cx.theme().primary)
                .child(
                    Icon::new(IconName::FileText)
                        .small()
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .when(self.edits.modified(slot), |tab| {
                    tab.child(caption("● Modified").text_color(cx.theme().primary))
                });
            let tabs = bar()
                .h(px(34.))
                .gap_1()
                .when(s == 1, |b| b.pr_2().child(copy()))
                .bg(cx.theme().muted)
                .child(tab)
                .child(div().flex_1())
                .when(total > 0, |b| {
                    b.child(
                        div()
                            .text_size(px(12.))
                            .text_color(color)
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(format!("{}{total}", ["−", "+"][s])),
                    )
                })
                .when(!f.bytes, |b| {
                    b.child(button(
                        ("edit-buffer", s),
                        "Edit",
                        !self.busy,
                        false,
                        None,
                        true,
                        cx.listener(move |w, _, win, cx| {
                            let offset = w.viewer.selection.filter(|v| v.0 == s).map_or(0, |v| v.2);
                            w.start_buffer(s, offset, win, cx)
                        }),
                    ))
                })
                .when(s == 0, |b| b.child(copy()));
            let breadcrumb = bar()
                .id(("file-path", s))
                .h(px(27.))
                .px_3()
                .gap_2()
                .bg(cx.theme().background)
                .tooltip(move |win, cx| Tooltip::new(path.clone()).build(win, cx))
                .child(
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(if present {
                            ["LEFT", "RIGHT"][s]
                        } else {
                            ["ABSENT ON LEFT", "ABSENT ON RIGHT"][s]
                        }),
                )
                .child(
                    Icon::new(IconName::ChevronRight)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    caption(parent)
                        .min_w_0()
                        .text_ellipsis_start()
                        .whitespace_nowrap(),
                );
            let cell = div()
                .min_w_0()
                .flex()
                .flex_col()
                .when(s == 1, |d| d.border_l_1().border_color(cx.theme().border))
                .child(tabs)
                .child(breadcrumb);
            header = header.child(if s == 0 {
                cell.w(px(v.left_width)).flex_shrink_0()
            } else {
                cell.flex_1()
            });
        }
        panel = panel.child(header);
        if f.bytes {
            return panel;
        }
        let rows = v.layout.rows.len();
        let list = uniform_list(
            "file-rows",
            rows,
            cx.processor(|w, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter(|&i| w.file.is_some() && i < w.viewer.layout.rows.len())
                    .map(|i| w.file_row(i, cx))
                    .collect()
            }),
        )
        .track_scroll(&v.scroll)
        .flex_1()
        .h_full()
        .min_w_0();
        let mut body = bar()
            .bg(themes::current(cx).background)
            .relative()
            .gap_0()
            .min_h_0()
            .flex_1()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .child(list)
                    .child(Scrollbar::vertical(&v.scroll)),
            )
            .child(self.overview(cx));
        if !unified {
            let border = themes::current(cx).border;
            body = body.child(
                div()
                    .id("divider")
                    .aria_label("Divider")
                    .absolute()
                    .left(px(v.left_width - 2.))
                    .top_0()
                    .bottom_0()
                    .w(px(4.))
                    .child(div().ml(px(2.)).w(px(1.)).h_full().bg(border))
                    .when(!semantic, |d| {
                        d.cursor_col_resize().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|w, _, _, cx| {
                                w.viewer.dragging = true;
                                cx.stop_propagation();
                            }),
                        )
                    }),
            );
        }
        let method = if semantic { "Difftastic" } else { "Text diff" };
        let footer = bar()
            .h(px(28.))
            .flex_shrink_0()
            .px_3()
            .bg(cx.theme().muted)
            .border_t_1()
            .border_color(cx.theme().border)
            .gap_2()
            .child(
                Icon::new(IconName::Replace)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(caption(method))
            .when(semantic && !f.language.is_empty(), |d| {
                d.child(caption("·")).child(caption(f.language.clone()))
            })
            .child(div().flex_1())
            .child(caption(format!(
                "{} lines left  ·  {} lines right",
                f.docs[0].lines(),
                f.docs[1].lines()
            )));
        panel
            .child(
                body.on_scroll(cx.listener(move |w, e: &ScrollEvent, _, cx| {
                    let delta = e.delta.pixel_delta(px(row_height));
                    let x = if e.modifiers.shift && delta.x == px(0.) {
                        delta.y
                    } else {
                        delta.x
                    };
                    if x != px(0.) {
                        let v = &mut w.viewer;
                        let max = v
                            .layout
                            .max_columns
                            .saturating_sub(v.columns[0].min(v.columns[1]));
                        if !v.wrap && max > 0 {
                            v.horizontal =
                                v.horizontal
                                    .saturating_add_signed(
                                        (-f32::from(x) / char_width).round() as isize
                                    )
                                    .min(max);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                })),
            )
            .child(footer)
    }
}
