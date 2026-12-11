mod diff;
mod edits;
mod filters;
mod fs;
mod gitignore;
mod syntax;
#[cfg(test)]
mod tests;
mod tree;
mod ui;

use gpui_kit::{AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};
use std::{cell::Cell, path::PathBuf, process::ExitCode, rc::Rc};

fn main() -> ExitCode {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let paths = match args.as_slice() {
        [] => None,
        [left, right] => Some([left.clone(), right.clone()]),
        _ => {
            eprintln!("Usage: leandiff [LEFT RIGHT]");
            return ExitCode::from(2);
        }
    };
    let options = WindowOptions {
        app_id: Some("org.leandiff.desktop".into()),
        titlebar: Some(TitlebarOptions {
            title: Some("LeanDiff".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(40.), px(40.)),
            size: size(px(1240.), px(800.)),
        })),
        ..Default::default()
    };
    let status = Rc::new(Cell::new(ExitCode::SUCCESS));
    let startup_status = status.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| ui::Desktop::new(paths, window, cx))
            });
            cx.spawn(async move |cx| {
                if let Err(e) = opening.await {
                    eprintln!("LeanDiff: {e:#}");
                    startup_status.set(ExitCode::FAILURE);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    status.get()
}
