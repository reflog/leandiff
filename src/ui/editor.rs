use super::*;
use component::input::{Editor, EditorState, InputEvent, Rope, RopeExt, Undo};

pub(super) struct Buffer {
    active: usize,
    last_edit: usize,
    panes: [Entity<EditorState>; 2],
    original: [Rope; 2],
    crlf: [bool; 2],
    readonly: [bool; 2],
    pub(super) save_on_finish: bool,
}

impl Buffer {
    fn changed(&self, side: usize, cx: &App) -> bool {
        self.panes[side].read(cx).text() != &self.original[side]
    }
}

impl Workspace {
    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.edits.dirty()
            || self
                .buffer
                .as_ref()
                .is_some_and(|b| (0..2).any(|s| b.changed(s, cx)))
    }

    pub(super) fn start_buffer(
        &mut self,
        side: usize,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = &self.file else { return };
        if self.busy || file.bytes || self.buffer.is_some() {
            return;
        }
        if self
            .tree
            .as_ref()
            .is_some_and(|t| t.excluded(&file.slots[side].name, false))
        {
            self.message = "This path is excluded by .gitignore.".into();
            cx.notify();
            return;
        }
        let text = &file.docs[side].text;
        let crlf = file.docs.each_ref().map(|doc| {
            doc.text.contains("\r\n")
                && doc
                    .text
                    .split_inclusive('\n')
                    .all(|line| !line.ends_with('\n') || line.ends_with("\r\n"))
        });
        let readonly = std::array::from_fn(|s| {
            (file.slots[0] == file.slots[1] && s != side)
                || self
                    .tree
                    .as_ref()
                    .is_some_and(|t| t.excluded(&file.slots[s].name, false))
        });
        let offset = offset.min(text.len());
        let cursor = if crlf[side] {
            offset - text[..offset].matches("\r\n").count()
        } else {
            offset
        };
        let panes = std::array::from_fn(|s| {
            let source = &file.docs[s].text;
            let value = if crlf[s] {
                source.replace("\r\n", "\n")
            } else {
                source.clone()
            };
            cx.new(|cx| EditorState::new(window, cx).default_value(value))
        });
        panes[side].update(cx, |state, cx| {
            let pos = state.text().offset_to_position(cursor);
            state.set_cursor_position(pos, window, cx);
        });
        for (s, pane) in panes.iter().enumerate() {
            cx.subscribe(pane, move |w, _, ev: &InputEvent, cx| {
                if let Some(b) = &mut w.buffer {
                    match ev {
                        InputEvent::Change => b.last_edit = s,
                        InputEvent::Focus => b.active = s,
                        _ => return,
                    }
                    cx.notify();
                }
            })
            .detach();
        }
        let original = panes.each_ref().map(|pane| pane.read(cx).text().clone());
        self.buffer = Some(Buffer {
            active: side,
            last_edit: side,
            readonly,
            panes,
            original,
            crlf,
            save_on_finish: false,
        });
        self.message.clear();
        cx.notify();
    }

    fn finish_buffer(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = &mut self.buffer else {
            return;
        };
        if self.busy {
            return;
        }
        window.focus(&self.focus, cx);
        if !(0..2).any(|s| buffer.changed(s, cx)) {
            self.buffer = None;
            if save {
                self.save(cx);
            }
            cx.notify();
            return;
        }
        let pending = [1 - buffer.last_edit, buffer.last_edit].map(|s| {
            buffer.changed(s, cx).then(|| {
                let text = buffer.panes[s].read(cx).text().to_string();
                (
                    s,
                    if buffer.crlf[s] {
                        text.replace("\r\n", "\n").replace('\n', "\r\n")
                    } else {
                        text
                    },
                )
            })
        });
        buffer.save_on_finish = save;
        let file = self.file.as_ref().unwrap().clone();
        self.edit("Updating comparison…", cx, move |edits| {
            for (s, text) in pending.into_iter().flatten() {
                edits.edit_text(&file, s, text)?;
            }
            Ok(())
        });
    }

    pub(super) fn buffer_panel(&self, window: &Window, cx: &Context<Self>) -> Div {
        let buffer = self.buffer.as_ref().unwrap();
        let file = self.file.as_ref().unwrap();
        let editor = buffer.panes[buffer.active].clone();
        let actions = bar()
            .size_full()
            .px_3()
            .child(button(
                "finish-edit",
                "Back to comparison",
                !self.busy,
                false,
                Some(IconName::ArrowLeft),
                true,
                cx.listener(|w, _, win, cx| w.finish_buffer(false, win, cx)),
            ))
            .child(div().flex_1())
            .child(button(
                "undo-text",
                "Undo edit (Ctrl+Z)",
                !self.busy,
                false,
                Some(IconName::Undo),
                false,
                move |_, win, cx| {
                    editor.read(cx).focus_handle(cx).focus(win, cx);
                    win.dispatch_action(Box::new(Undo), cx);
                },
            ))
            .when(self.dirty(cx), |bar| {
                bar.child(
                    button(
                        "save-edit",
                        "Save changes (Ctrl+S)",
                        !self.busy,
                        false,
                        None,
                        false,
                        cx.listener(|w, _, win, cx| w.finish_buffer(true, win, cx)),
                    )
                    .icon(Icon::default().data(include_bytes!("../../assets/save.svg"))),
                )
            });
        let title = if matches!(window.window_decorations(), Decorations::Client { .. }) {
            component::TitleBar::new().child(actions).into_any_element()
        } else {
            div().h(px(36.)).child(actions).into_any_element()
        };
        let font = cx.global::<fonts::CodeFont>();
        let mut panes = div().flex().flex_1().min_h_0();
        for (s, state) in buffer.panes.iter().enumerate() {
            let modified = self.edits.modified(&file.slots[s]) || buffer.changed(s, cx);
            let header = bar()
                .h(px(35.))
                .px_3()
                .bg(cx.theme().muted)
                .child(caption(["LEFT", "RIGHT"][s]).text_color(side_color(s, cx)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_ellipsis()
                        .child(navigator::basename(&file.slots[s].name)),
                )
                .when(modified, |h| {
                    h.child(caption("● Modified").text_color(cx.theme().primary))
                })
                .when(buffer.readonly[s], |h| h.child(caption("Read only")));
            panes = panes.child(
                half()
                    .flex()
                    .flex_col()
                    .when(s == 1, |p| p.border_l_1().border_color(cx.theme().border))
                    .child(header)
                    .child(
                        Editor::new(state)
                            .aria_label(["Left text buffer", "Right text buffer"][s])
                            .readonly(buffer.readonly[s] || self.busy)
                            .appearance(false)
                            .bordered(false)
                            .h(relative(1.))
                            .font_family(font.family(cx))
                            .text_size(px(f32::from(font.size))),
                    ),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(|w, e: &KeyDownEvent, win, cx| {
                let key = e.keystroke.key.as_str();
                if (e.keystroke.modifiers == Modifiers::control() && key == "s")
                    || (e.keystroke.modifiers == Modifiers::default() && key == "f2")
                {
                    w.finish_buffer(key == "s", win, cx);
                    cx.stop_propagation();
                    win.prevent_default();
                }
            }))
            .child(title)
            .child(panes)
            .when(!self.message.is_empty(), |p| {
                p.child(div().px_3().py_1().child(caption(self.message.clone())))
            })
    }
}
