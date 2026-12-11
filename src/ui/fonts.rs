use super::{workspace::Workspace, *};
use anyhow::{Context as _, Result};
use component::menu::{PopupMenu, PopupMenuItem};
use std::{
    collections::BTreeSet, env, fs, io::Write, path::PathBuf, process::Command, sync::LazyLock,
};

const SIZES: [u8; 10] = [10, 11, 12, 13, 14, 16, 18, 20, 24, 28];

#[derive(Clone)]
pub(super) struct CodeFont {
    family: Option<String>,
    pub size: u8,
}

impl Global for CodeFont {}

fn settings_path() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .map(|p| p.join("leandiff/code-font"))
}

impl CodeFont {
    pub fn load() -> Self {
        let contents = settings_path()
            .and_then(|p| fs::read_to_string(p).ok())
            .unwrap_or_default();
        let mut lines = contents.lines();
        let size = lines
            .next()
            .and_then(|s| s.parse().ok())
            .filter(|n| SIZES.contains(n))
            .unwrap_or(14);
        Self {
            size,
            family: lines.next().filter(|s| !s.is_empty()).map(str::to_owned),
        }
    }

    fn persist(&self) -> Result<()> {
        let path = settings_path().context("No configuration directory")?;
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        writeln!(
            tmp,
            "{}\n{}",
            self.size,
            self.family.as_deref().unwrap_or_default()
        )?;
        tmp.persist(path)?;
        Ok(())
    }

    pub fn family(&self, cx: &App) -> SharedString {
        self.family
            .clone()
            .map(SharedString::from)
            .unwrap_or_else(|| cx.theme().mono_font_family.clone())
    }

    pub fn monospaced(&self) -> bool {
        self.family
            .as_ref()
            .is_none_or(|name| MONOSPACED.contains(name))
    }

    pub fn row_height(&self) -> f32 {
        f32::from(self.size) + 8.
    }
}

// Fontconfig's spacing metadata also finds fixed-width families without "Mono" in their name.
static MONOSPACED: LazyLock<BTreeSet<String>> =
    LazyLock::new(|| families(":spacing=100:charset=41-5a"));
static INSTALLED: LazyLock<BTreeSet<String>> = LazyLock::new(|| families(":charset=41-5a"));

fn families(pattern: &str) -> BTreeSet<String> {
    Command::new("fc-list")
        .args([pattern, "--format=%{family[0]}\n"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn option(
    label: String,
    checked: bool,
    target: &WeakEntity<Workspace>,
    apply: impl Fn(&mut CodeFont) + 'static,
) -> PopupMenuItem {
    let target = target.clone();
    PopupMenuItem::new(label)
        .checked(checked)
        .on_click(move |_, _, cx| {
            let _ = target.update(cx, |w, cx| {
                let font = cx.global_mut::<CodeFont>();
                apply(font);
                if let Err(e) = font.persist() {
                    w.message = format!("Could not store font preference: {e:#}");
                }
                cx.refresh_windows();
            });
        })
}

pub(super) fn menus(
    menu: PopupMenu,
    target: &WeakEntity<Workspace>,
    win: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let active = cx.global::<CodeFont>().clone();
    let size = active.size;
    let family_target = target.clone();
    let size_target = target.clone();
    menu.submenu("Font family", win, cx, move |menu, win, cx| {
        let mut menu = menu.scrollable(true).max_h(px(360.)).item(option(
            "System monospace".into(),
            active.family.is_none(),
            &family_target,
            |f| f.family = None,
        ));
        for name in MONOSPACED.iter() {
            menu = menu.item(option(
                name.clone(),
                active.family.as_ref() == Some(name),
                &family_target,
                move |f| f.family = Some(name.clone()),
            ));
        }
        let target = family_target.clone();
        let selected = active.family.clone();
        menu.separator()
            .submenu("Other installed fonts", win, cx, move |menu, _, _| {
                let mut menu = menu.scrollable(true).max_h(px(360.));
                for name in INSTALLED.difference(&MONOSPACED) {
                    menu = menu.item(option(
                        name.clone(),
                        selected.as_ref() == Some(name),
                        &target,
                        move |f| f.family = Some(name.clone()),
                    ));
                }
                menu
            })
    })
    .submenu("Font size", win, cx, move |mut menu, _, _| {
        for n in SIZES {
            menu = menu.item(option(
                format!("{n} px"),
                size == n,
                &size_target,
                move |f| f.size = n,
            ));
        }
        menu
    })
}
