use super::{viewer::Viewer, *};
use crate::{
    diff::{FileView, Hunk},
    edits::Edits,
    fs::{Kind, Slot},
    tree::{Tree, status},
};
use anyhow::Result;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

pub(super) struct Workspace {
    pub(super) desktop: WeakEntity<Desktop>,
    pub folder: bool,
    pub focus: FocusHandle,
    fields: [Entity<InputState>; 2],
    // Keep the original file-system spelling for paths selected with a picker or CLI.
    original: [PathBuf; 2],
    pub query: Entity<InputState>,
    pub busy: bool,
    pub edits: Edits,
    pub message: String,
    pub tree: Option<Arc<Tree>>,
    base_tree: Option<Arc<Tree>>,
    pub file: Option<Arc<FileView>>,
    pub(super) forward: Option<Arc<FileView>>,
    pub expanded: BTreeSet<PathBuf>,
    pub filter: usize,
    pub filters: crate::filters::FileFilters,
    pub selected: Option<PathBuf>,

    pub(super) paths_open: bool,
    pub(super) sidebar_open: Option<bool>,
    pub folder_scroll: UniformListScrollHandle,
    pub visible: Vec<PathBuf>,
    pub viewer: Viewer,
    pub(super) buffer: Option<editor::Buffer>,
}

impl Workspace {
    pub fn new(
        desktop: WeakEntity<Desktop>,
        folder: bool,
        paths: Option<&[PathBuf; 2]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let original = paths.cloned().unwrap_or_default();
        let fields = original.each_ref().map(|p| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Enter a path…")
                    .default_value(p.to_string_lossy().into_owned())
            })
        });
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find path…"));
        for field in &fields {
            cx.subscribe_in(field, window, |w: &mut Self, _, ev, win, cx| match ev {
                InputEvent::PressEnter { .. } => w.compare(win, cx),
                InputEvent::Change => {
                    cx.notify();
                }
                _ => (),
            })
            .detach();
        }
        cx.subscribe(&query, |w: &mut Self, _, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                w.refresh_visible(cx);
                cx.notify();
            }
        })
        .detach();
        let mut w = Self {
            desktop,
            folder,
            focus: cx.focus_handle(),
            fields,
            original,
            query,
            busy: false,
            edits: Edits::default(),
            message: String::new(),
            tree: None,
            base_tree: None,
            file: None,
            forward: None,
            expanded: Default::default(),
            filter: 1,
            filters: Default::default(),
            selected: None,

            paths_open: paths.is_none(),
            sidebar_open: None,
            folder_scroll: Default::default(),
            visible: vec![],
            viewer: Viewer::default(),
            buffer: None,
        };
        if paths.is_some() {
            window.focus(&w.focus, cx);
            w.compare(window, cx);
        }
        w
    }

    fn reset(&mut self) {
        self.tree = None;
        self.base_tree = None;
        self.file = None;
        self.forward = None;

        self.selected = None;
        self.visible.clear();
        self.message.clear();
    }

    fn paths(&self, cx: &gpui::App) -> [PathBuf; 2] {
        std::array::from_fn(|s| {
            let value = self.fields[s].read(cx).value();
            if self.original[s].to_string_lossy() == value.as_ref() {
                self.original[s].clone()
            } else {
                PathBuf::from(value.as_str())
            }
        })
    }

    fn work<T: Send + 'static>(
        &mut self,
        label: &str,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;

        self.message = label.into();
        cx.notify();
        let job = cx.background_executor().spawn(async move { work() });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |w, cx| {
                w.busy = false;
                w.message.clear();
                match result {
                    Ok(value) => done(w, value, cx),
                    Err(e) => w.message = format!("{e:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn compare(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let paths = self.paths(cx);
        if paths.iter().any(|p| p.as_os_str().is_empty()) {
            self.message = "Choose both paths to compare.".into();
            cx.notify();
            return;
        }
        if self.edits.dirty() {
            let answer = win.prompt(
                PromptLevel::Warning,
                "Discard unsaved changes and start a new comparison?",
                None,
                &[
                    PromptButton::cancel("Keep editing"),
                    PromptButton::new("Discard and compare"),
                ],
                cx,
            );
            cx.spawn_in(win, async move |this, cx| {
                if answer.await == Ok(1) {
                    let _ = this.update_in(cx, |w, win, cx| {
                        win.focus(&w.focus, cx);
                        w.start_comparison(paths, cx);
                    });
                }
            })
            .detach();
        } else {
            win.focus(&self.focus, cx);
            self.start_comparison(paths, cx);
        }
    }

    fn start_comparison(&mut self, paths: [PathBuf; 2], cx: &mut Context<Self>) {
        if self.original != paths {
            self.expanded.clear();
            self.folder_scroll = Default::default();
        }
        self.paths_open = false;
        self.edits = Edits::default();
        self.original = paths.clone();
        self.reset();
        if self.folder {
            self.scan_folders(paths, self.filters.respect_gitignore, cx);
        } else {
            let depth = self.viewer.depth;
            self.work(
                "Comparing files…",
                cx,
                move || {
                    FileView::load(
                        [Slot::standalone(&paths[0])?, Slot::standalone(&paths[1])?],
                        [true; 2],
                        depth,
                    )
                },
                |w, f, _| w.install_file(f),
            );
        }
    }

    fn scan_folders(
        &mut self,
        paths: [PathBuf; 2],
        respect_gitignore: bool,
        cx: &mut Context<Self>,
    ) {
        let scanned = Arc::new(AtomicUsize::default());
        let progress = Arc::downgrade(&scanned);
        let matching = self.filters.matching;
        let edits = self.edits.clone();
        self.work(
            "Comparing folders…",
            cx,
            move || {
                let base = Arc::new(Tree::load(paths, respect_gitignore, &scanned)?);
                let view = edits.folder_view(&base, matching);
                Ok((base, view))
            },
            move |w, (base, view), cx| {
                w.filters.respect_gitignore = respect_gitignore;
                w.base_tree = Some(base);
                w.file = None;
                w.forward = None;
                w.install_tree(view, cx);
            },
        );
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let Some(count) = progress.upgrade() else {
                    break;
                };
                if this
                    .update(cx, |w, cx| {
                        w.message = format!(
                            "Comparing folders… {} entries scanned",
                            count.load(Ordering::Relaxed)
                        );
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn gitignore_toggle(&self, cx: &Context<Self>) -> component::checkbox::Checkbox {
        component::checkbox::Checkbox::new("respect-gitignore")
            .label("Respect .gitignore")
            .checked(self.filters.respect_gitignore)
            .small()
            .disabled(self.busy)
            .on_click(cx.listener(|w, &enabled, _, cx| {
                if let Some(tree) = &w.base_tree {
                    w.scan_folders(tree.roots.clone(), enabled, cx);
                } else {
                    w.filters.respect_gitignore = enabled;
                    cx.notify();
                }
            }))
    }

    pub(super) fn set_matching(
        &mut self,
        matching: crate::filters::Matching,
        cx: &mut Context<Self>,
    ) {
        let Some(base) = self.base_tree.clone() else {
            return;
        };
        let edits = self.edits.clone();
        self.work(
            "Matching paths…",
            cx,
            move || Ok(edits.folder_view(&base, matching)),
            move |w, tree, cx| {
                w.filters.matching = matching;
                w.forward = None;
                w.install_tree(tree, cx);
            },
        );
    }

    fn install_tree(&mut self, tree: Arc<Tree>, cx: &mut Context<Self>) {
        self.message = format!(
            "{} {} compared",
            tree.entries.len(),
            if tree.entries.len() == 1 {
                "entry"
            } else {
                "entries"
            }
        );
        self.tree = Some(tree);
        self.refresh_visible(cx);
    }

    fn install_file(&mut self, file: FileView) {
        self.file = Some(Arc::new(file));
        self.forward = None;
        self.viewer.reset_layout();
    }

    pub fn inspect(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(tree) = &self.tree else { return };
        let entry = &tree.entries[path];
        if entry.iter().flatten().any(|i| i.kind == Kind::Folder) {
            if !self.expanded.remove(path) {
                self.expanded.insert(path.into());
            }
            self.refresh_visible(cx);
            cx.notify();
            return;
        }
        if !entry
            .iter()
            .flatten()
            .all(|i| matches!(i.kind, Kind::File { .. }))
        {
            self.message = format!("{} · {}", path.display(), status(entry).label());
            cx.notify();
            return;
        }
        let slots = tree.slots(path);
        self.open_file(slots, entry.each_ref().map(Option::is_some), cx);
    }

    pub fn open_file(&mut self, slots: [Slot; 2], present: [bool; 2], cx: &mut Context<Self>) {
        let depth = self.viewer.depth;
        let edits = self.edits.clone();
        self.work(
            "Comparing files…",
            cx,
            move || edits.load_file(slots, present, depth),
            |w, f, _| w.install_file(f),
        );
    }

    pub(super) fn edit(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Edits) -> Result<()> + Send + 'static,
    ) {
        let mut edits = self.edits.clone();
        let base_tree = self.base_tree.clone();
        let matching = self.filters.matching;
        let file = self.file.clone().or_else(|| self.forward.clone());
        let depth = self.viewer.depth;
        self.work(
            label,
            cx,
            move || {
                change(&mut edits)?;
                let refreshed = file
                    .map(|f| {
                        edits.load_file(
                            f.slots.clone(),
                            f.docs.each_ref().map(|d| d.item.is_some()),
                            depth,
                        )
                    })
                    .transpose();
                let tree = base_tree.map(|t| edits.folder_view(&t, matching));
                Ok((edits, refreshed, tree))
            },
            |w, (edits, file, tree), cx| {
                w.edits = edits;
                w.tree = tree;
                w.refresh_visible(cx);
                match file {
                    Ok(Some(file)) if w.file.is_some() => w.install_file(file),
                    Ok(file) => w.forward = file.map(Arc::new),
                    Err(e) => {
                        w.file = None;
                        w.forward = None;
                        w.message = format!("Could not refresh the file comparison: {e:#}");
                    }
                }
                if w.buffer.take().is_some_and(|b| b.save_on_finish) {
                    w.save(cx);
                }
            },
        );
    }

    pub fn copy_entry(&mut self, path: PathBuf, src: usize, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        let Some(entry) = tree.entries.get(&path) else {
            return;
        };
        if entry[src].is_none()
            || matches!(
                status(entry),
                crate::tree::Status::Conflict | crate::tree::Status::Special
            )
        {
            return;
        }
        self.edit("Copying entry…", cx, move |edits| {
            edits.copy_entry(&tree, &path, src)
        });
    }

    pub fn copy_file(&mut self, src: usize, hunk: Option<Hunk>, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else {
            return;
        };
        if self
            .tree
            .as_ref()
            .is_some_and(|tree| tree.excluded(&file.slots[1 - src].name, false))
        {
            self.message = "Destination is excluded by .gitignore.".into();
            cx.notify();
            return;
        }
        self.edit("Copying…", cx, move |edits| {
            edits.copy_file(&file, src, hunk.as_ref())
        });
    }

    pub(super) fn undo(&mut self, cx: &mut Context<Self>) {
        if self.edits.can_undo() {
            self.edit("Undoing change…", cx, |edits| {
                edits.undo();
                Ok(())
            });
        }
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        if !self.edits.dirty() {
            return;
        }
        let mut edits = self.edits.clone();
        self.work(
            "Saving…",
            cx,
            move || {
                let result = edits.save();
                Ok((edits, result))
            },
            |w, (edits, result), _| {
                w.edits = edits;
                w.message = match result {
                    Ok(()) => "Changes saved.".into(),
                    Err(e) => format!("Save failed: {e:#}"),
                };
            },
        );
    }

    fn browse(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: !self.folder,
            directories: self.folder,
            multiple: false,
            prompt: None,
        });
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = selection.await;
            let _ = this.update_in(cx, |w, window, cx| {
                w.busy = false;
                match result {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => {
                        w.original[side] = paths[0].clone();
                        w.fields[side].update(cx, |f, cx| {
                            f.set_value(paths[0].to_string_lossy().into_owned(), window, cx)
                        });
                        w.expanded.clear();
                    }
                    Ok(Err(e)) => w.message = format!("{e:#}"),
                    Err(e) => w.message = e.to_string(),
                    _ => (),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn swap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut paths = self.paths(cx);
        paths.swap(0, 1);
        for (i, p) in paths.iter().enumerate() {
            self.fields[i].update(cx, |f, cx| {
                f.set_value(p.to_string_lossy().into_owned(), window, cx)
            });
        }
        self.original = paths;
        if let Some(base) = &mut self.base_tree {
            Arc::make_mut(base).swap();
        }
        if let Some(tree) = self.tree.as_mut() {
            let t = Arc::make_mut(tree);
            t.swap();
            self.refresh_visible(cx);
        }
        for file in self.file.iter_mut().chain(self.forward.iter_mut()) {
            Arc::make_mut(file).swap();
        }
        self.viewer.reset_layout();
        cx.notify();
    }

    fn history(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.busy || self.tree.is_none() {
            return;
        }
        if forward && self.forward.is_some() || !forward && self.file.is_some() {
            std::mem::swap(&mut self.file, &mut self.forward);
            self.message.clear();

            cx.notify();
        }
    }

    pub(super) fn path_button(&self, cx: &Context<Self>) -> Button {
        button(
            "edit-paths",
            "Open paths…",
            !self.busy,
            false,
            Some(IconName::FolderOpen),
            true,
            cx.listener(|w, _, _, cx| {
                w.paths_open = true;

                cx.notify();
            }),
        )
    }

    pub(super) fn history_button(&self, forward: bool, cx: &Context<Self>) -> Button {
        let (id, label, icon) = if forward {
            ("forward", "Return to file", IconName::ArrowRight)
        } else if self.tree.is_some() {
            ("back", "Back to folders", IconName::ArrowLeft)
        } else {
            ("folders", "Folder view", IconName::Folder)
        };
        button(
            id,
            label,
            !self.busy,
            false,
            Some(icon),
            !forward,
            cx.listener(move |w, _, win, cx| {
                if !forward && w.tree.is_none() {
                    let _ = w.desktop.update(cx, |d, cx| {
                        d.workspaces[0].update(cx, |folders, cx| folders.history(false, cx));
                        d.activate(0, win, cx);
                    });
                } else {
                    w.history(forward, cx);
                    win.focus(&w.focus, cx);
                }
            }),
        )
    }

    fn path_field(&self, side: usize, cx: &Context<Self>) -> Div {
        let noun = if self.folder { "folder" } else { "file" };
        div()
            .flex_1()
            .min_w_0()
            .p_3()
            .bg(cx.theme().muted)
            .border_t_2()
            .border_color(side_color(side, cx))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                bar()
                    .child(
                        Icon::new(if self.folder {
                            IconName::Folder
                        } else {
                            IconName::FileText
                        })
                        .small()
                        .text_color(side_color(side, cx)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .child(format!("{} {noun}", ["Left", "Right"][side])),
                    ),
            )
            .child(
                bar()
                    .child(half().child(Input::new(&self.fields[side]).disabled(self.busy)))
                    .child(button(
                        ("browse", side),
                        "Browse",
                        !self.busy,
                        false,
                        Some(IconName::FolderOpen),
                        true,
                        cx.listener(move |w, _, win, cx| w.browse(side, win, cx)),
                    )),
            )
    }

    fn chooser(&self, width: f32, cx: &Context<Self>) -> Div {
        let folders = self.folder;
        let has_result = self.tree.is_some() || self.file.is_some();
        let form = div()
            .w_full()
            .max_w(px(900.))
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if folders {
                        "Compare folders"
                    } else {
                        "Compare files"
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .when(width < 680., |d| d.flex_col())
                    .child(self.path_field(0, cx))
                    .child(self.path_field(1, cx)),
            )
            .when(folders, |d| d.child(self.gitignore_toggle(cx)))
            .child(
                bar()
                    .pt_2()
                    .child(button(
                        "swap",
                        "Swap sides",
                        !self.busy && self.fields.iter().any(|f| f.read(cx).text().len() > 0),
                        false,
                        Some(IconName::Replace),
                        true,
                        cx.listener(|w, _, win, cx| w.swap(win, cx)),
                    ))
                    .child(div().flex_1())
                    .when(has_result, |b| {
                        b.child(button(
                            "close-paths",
                            "Back",
                            !self.busy,
                            false,
                            None,
                            true,
                            cx.listener(|w, _, win, cx| {
                                w.paths_open = false;
                                win.focus(&w.focus, cx);
                                cx.notify();
                            }),
                        ))
                    })
                    .child(button(
                        "compare",
                        "Compare",
                        !self.busy && self.fields.iter().all(|f| f.read(cx).text().len() > 0),
                        true,
                        Some(IconName::ArrowRight),
                        true,
                        cx.listener(|w, _, win, cx| {
                            w.compare(win, cx);
                        }),
                    )),
            );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .justify_center()
            .items_start()
            .pl_6()
            .child(form)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.buffer.is_some() {
            return self.buffer_panel(window, cx);
        }
        let available = f32::from(window.viewport_size().width);
        let dock = self.sidebar_width(available);
        let mut outer = div()
            .size_full()
            .text_color(cx.theme().foreground)
            .relative()
            .track_focus(&self.focus)
            .min_h_0()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|w, _, _, cx| w.history(false, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|w, _, _, cx| w.history(true, cx)),
            )
            .on_key_down(cx.listener(|w, e: &KeyDownEvent, win, cx| {
                let key = e.keystroke.key.as_str();
                if key == "f2" && !w.paths_open && w.file.is_some() && w.focus.is_focused(win) {
                    let (side, _, offset) = w.viewer.selection.unwrap_or((0, 0, 0));
                    w.start_buffer(side, offset, win, cx);
                    cx.stop_propagation();
                    return;
                }
                if e.keystroke.modifiers == Modifiers::control()
                    && matches!(key, "z" | "s")
                    && (key == "s"
                        || (!w.paths_open && !w.query.read(cx).focus_handle(cx).is_focused(win)))
                {
                    if key == "z" {
                        w.undo(cx);
                    } else {
                        w.save(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if e.keystroke.modifiers.control && key == "b" {
                    w.sidebar_open =
                        Some(w.sidebar_width(f32::from(win.viewport_size().width)) == 0.);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if !w.paths_open && w.file.is_some() && key == "f7" {
                    w.viewer.jump(!e.keystroke.modifiers.shift);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if !w.paths_open
                    && w.focus.is_focused(win)
                    && w.folder_key(key, e.keystroke.modifiers, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                match key {
                    "back" | "browserback" => w.history(false, cx),
                    "forward" | "browserforward" => w.history(true, cx),
                    _ => (),
                }
                if key == "c"
                    && e.keystroke.modifiers.control
                    && w.focus.is_focused(win)
                    && let (Some((s, a, b)), Some(f)) = (w.viewer.selection, &w.file)
                    && a != b
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        f.docs[s].text[a.min(b)..a.max(b)].to_owned(),
                    ));
                }
                if key == "escape" && w.paths_open && (w.tree.is_some() || w.file.is_some()) {
                    w.paths_open = false;
                    win.focus(&w.focus, cx);
                    cx.notify();
                }
                if e.keystroke.modifiers == Modifiers::alt()
                    && matches!(key, "left" | "right")
                    && !w.paths_open
                    && !w.query.read(cx).focus_handle(cx).is_focused(win)
                {
                    if !e.is_held {
                        w.copy_toward(usize::from(key == "right"), cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if key == "backspace" && w.focus.is_focused(win) {
                    w.history(false, cx);
                }
            }));
        outer = outer.child(self.session_bar(window, cx));
        let content = if self.paths_open || (self.tree.is_none() && self.file.is_none()) {
            self.chooser(available - dock, cx)
        } else if self.file.is_some() {
            self.file_panel(available - dock, dock, window, cx)
        } else {
            self.folder_panel(dock > 0., cx)
        };
        outer = outer.child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .when(dock > 0., |r| r.child(self.navigator(dock, cx)))
                .child(div().min_w_0().flex_1().flex().flex_col().child(content)),
        );
        if !self.message.is_empty() {
            outer = outer.child(
                bar()
                    .flex_shrink_0()
                    .min_h(px(28.))
                    .px_4()
                    .bg(cx.theme().group_box)
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(caption(self.message.clone())),
            );
        }
        outer
    }
}
