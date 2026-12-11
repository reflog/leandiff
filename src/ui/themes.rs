use super::*;
use component::{
    ThemeRegistry,
    menu::{PopupMenu, PopupMenuItem},
};

struct CodeTheme(Option<Theme>);
impl Global for CodeTheme {}

pub(super) fn init(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    for data in [
        include_str!("../../assets/themes/catppuccin.json"),
        include_str!("../../assets/themes/gruvbox.json"),
        include_str!("../../assets/themes/solarized.json"),
    ] {
        registry
            .load_themes_from_str(data)
            .expect("bundled GPUI Kit theme");
    }
    let name = preferences::read("code-theme").unwrap_or_default();
    select(name.trim(), cx);
}

fn select(name: &str, cx: &mut App) {
    let theme = ThemeRegistry::global(cx).themes().get(name).map(|config| {
        let mut theme = cx.theme().clone();
        theme.apply_config(config);
        theme
    });
    cx.set_global(CodeTheme(theme));
}

pub(super) fn current(cx: &App) -> &Theme {
    cx.global::<CodeTheme>()
        .0
        .as_ref()
        .unwrap_or_else(|| cx.theme())
}

pub(super) fn menu(
    menu: PopupMenu,
    target: &WeakEntity<Workspace>,
    win: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let target = target.clone();
    menu.submenu("Code theme", win, cx, move |menu, _, cx| {
        let active = cx.global::<CodeTheme>().0.as_ref().map(Theme::theme_name);
        let option = |label: SharedString, name: SharedString| {
            let target = target.clone();
            PopupMenuItem::new(label)
                .checked(active.map_or(name.is_empty(), |n| n == &name))
                .on_click(move |_, _, cx| {
                    select(name.as_ref(), cx);
                    if let Err(e) = preferences::write("code-theme", &name) {
                        let _ = target.update(cx, |w, _| {
                            w.message = format!("Could not store code theme: {e:#}")
                        });
                    }
                    cx.refresh_windows();
                })
        };
        let mut menu = menu
            .scrollable(true)
            .max_h(px(420.))
            .item(option("Follow desktop".into(), "".into()))
            .separator();
        for config in ThemeRegistry::global(cx).sorted_themes() {
            menu = menu.item(option(config.name.clone(), config.name.clone()));
        }
        menu
    })
}
