mod browser;
mod code;
mod editor;
mod fonts;
mod layout;
#[cfg(test)]
mod layout_tests;
mod navigator;
mod preferences;
mod themes;
mod viewer;
mod workspace;

use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, Theme,
        button::{Button, ButtonVariants},
    },
    prelude::*,
    *,
};
use std::path::PathBuf;
use workspace::Workspace;

fn sync_appearance(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    Theme::update(cx, |theme| {
        let dark = theme.is_dark();
        let tone =
            |dark_color, light_color| rgb(if dark { dark_color } else { light_color }).into();
        let c = &mut theme.colors;
        c.background = tone(0x282c33, 0xfafafa);
        c.foreground = tone(0xdce0e5, 0x303743);
        c.muted = tone(0x2f343e, 0xeff1f4);
        c.muted_foreground = tone(0xa6aebc, 0x5e6978);
        c.group_box = tone(0x363c47, 0xe7ebf1);
        c.border = tone(0x444b58, 0xd4dae2);
        c.primary = tone(0x96bef3, 0x285e9a);
        c.primary_foreground = tone(0x172b46, 0xffffff);
        c.primary_hover = tone(0xabcdf9, 0x214f84);
        c.primary_active = tone(0x85addd, 0x194677);
        c.ring = c.primary;
        c.list = c.background;
        c.list_active = tone(0x38485c, 0xdae7f6);
        c.list_hover = tone(0x343b47, 0xe7ecf2);
        c.table_head = c.muted;
        c.table_row_border = tone(0x30353e, 0xe7eaf0);
        c.popover = c.muted;
        c.popover_foreground = c.foreground;
        c.secondary = c.group_box;
        c.secondary_foreground = c.foreground;
        c.accent = c.list_hover;
        c.accent_foreground = c.foreground;
        c.input = c.border;
    });
}

fn side_color(side: usize, cx: &App) -> Hsla {
    diff_color(side, cx.theme())
}

fn diff_color(side: usize, theme: &Theme) -> Hsla {
    let colors = if theme.is_dark() {
        [0xf1a7aa, 0x8bdbb7]
    } else {
        [0xa33a49, 0x166746]
    };
    rgb(colors[side]).into()
}

fn bar() -> Div {
    div().flex().items_center().gap_2()
}
fn half() -> Div {
    div().flex_1().min_w_0().overflow_hidden()
}
fn caption(t: impl Into<SharedString>) -> Div {
    div().text_xs().opacity(0.75).child(t.into())
}

fn button(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    enabled: bool,
    active: bool,
    glyph: Option<IconName>,
    show_text: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let title = title.into();
    let b = Button::new(id)
        .small()
        .disabled(!enabled)
        .accessibility_label(title.clone());
    let b = if active { b.primary() } else { b.ghost() };
    let b = b.when_some(glyph, |b, glyph| b.icon(glyph));
    if show_text {
        b.label(title)
    } else {
        b.tooltip(title)
    }
    .on_click(click)
}

pub struct Desktop {
    active: usize,
    workspaces: [Entity<Workspace>; 2],
}

impl Desktop {
    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        let focus = self.workspaces[index].read(cx).focus.clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    pub fn new(paths: Option<[PathBuf; 2]>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let active = usize::from(
            paths
                .as_ref()
                .is_some_and(|p| p[0].metadata().is_ok_and(|m| !m.is_dir())),
        );
        sync_appearance(window, cx);
        cx.set_global(fonts::CodeFont::load());
        themes::init(cx);
        window.observe_window_appearance(sync_appearance).detach();
        let desktop = cx.weak_entity();
        let workspaces = std::array::from_fn(|i| {
            cx.new(|cx| {
                Workspace::new(
                    desktop.clone(),
                    i == 0,
                    paths.as_ref().filter(|_| i == active),
                    window,
                    cx,
                )
            })
        });
        let sessions = workspaces.clone();
        window.on_window_should_close(cx, move |window, cx| {
            if !sessions.iter().any(|w| w.read(cx).dirty(cx)) {
                return true;
            }
            if sessions
                .iter()
                .any(|w| w.read(cx).busy && w.read(cx).dirty(cx))
            {
                return false;
            }
            let answer = window.prompt(
                PromptLevel::Warning,
                "Close LeanDiff with unsaved changes?",
                None,
                &[
                    PromptButton::cancel("Keep editing"),
                    PromptButton::new("Discard and close"),
                ],
                cx,
            );
            window
                .spawn(cx, async move |cx| {
                    if answer.await == Ok(1) {
                        let _ = cx.update(|window, _| window.remove_window());
                    }
                })
                .detach();
            false
        });
        Self { active, workspaces }
    }
}

impl Render for Desktop {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.workspaces[self.active].clone()
    }
}
