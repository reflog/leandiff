# LeanDiff

LeanDiff is a Linux desktop app for comparing folders and files. Inspect changes side by side, copy a change in either direction, or edit the text in either pane. Changes stay in memory until you save. LeanDiff is written in Rust, uses GPUI Kit, and includes Difftastic for syntax-aware comparisons.

![A Rust file comparison with two changes in the outline and left and right copy arrows at the center divider](docs/leandiff.png)

## Run

Install Rust with rustup, a C/C++ toolchain for the bundled Tree-sitter grammars, pkg-config, and the Linux development libraries for Fontconfig, FreeType, xkbcommon, X11 and Wayland. Run from a graphical session with a working graphics driver.

```sh
cargo run --locked -- ./original ./working-copy
```

Pass two directories to open the folder tree or two files to open a diff. Run `cargo run --locked` to choose paths in the app. With mise, the equivalent command is `mise run start ./original ./working-copy`.

## Compare folders

![An expanded folder comparison showing modified and identical files, a document missing on the right, and two Rust files missing on the left](docs/folder-diff.png)

- Search the folder tree by path or filter by status. Double-click a file to see its diff and change outline. Choose **Back to folders** in the top bar to return to the same folder selection and filters. When comparing two files directly, **Folder view** opens the folder workspace.
- Folder comparisons respect both sides’ `.gitignore` rules by default, including nested rules and exceptions. Excluded paths are skipped during scanning and directory copies. Turn off **File Filters → Respect .gitignore** to rescan both folders with ignored entries included. Changing this setting preserves pending edits and undo history.
- Open **File Filters** to combine file statuses and filename categories. Media starts hidden. **Ignore Filename Case** and **Normalize Unicode Paths** pair corresponding names while preserving each side’s spelling. Status and filename filters only change which scanned entries are displayed.
- Right-click a tree entry to copy a file, symlink, or directory. Directory copies merge the source subtree and preserve destination-only entries.

## Compare and edit files

- Click a line range in **Change outline** to jump to a difference. **F7** and **Shift+F7** move to the next and previous change. **Ctrl+B** toggles the sidebar.
- Choose **Open paths…** to edit or swap the comparison’s inputs. Hover over a path beneath a filename tab to see its full location.
- Switch between **All lines**, **Differences**, and **Context** above the panes. The **View** menu controls wrapping and structural or text comparison. Text comparison also supports unified layout, a movable divider, and word or character highlights. Use Shift+wheel to scroll long unwrapped lines.
- Choose **View → Font family** or **Font size** to set the comparison typeface and size. LeanDiff lists monospaced families first, offers other installed families in a submenu, and remembers the selection across launches.
- Choose **View → Code theme** to change the colors in both diff panes. **Follow desktop** tracks the system appearance. You can also pick a GPUI Kit light or dark theme, including Catppuccin, Gruvbox, and Solarized. LeanDiff remembers your choice.
- Double-click text or choose **Edit** beside a filename to edit either pane. **F2** opens the editor at the selected position. **Ctrl+Z** undoes typing, deletion, or paste in the focused buffer. Choose **Back to comparison** or press **F2** again to refresh the diff with your edits.
- Binary and non-UTF-8 files use byte comparison, as do files larger than 2 MiB or with more than 30,000 line breaks. You can still copy the whole file.
- The arrows at the center of the file header copy the whole file, including binary or oversized files. Use the gutter arrows beside a change to copy just that change.

## Copy, undo, and save

| Shortcut | Action in a comparison |
| --- | --- |
| **Alt+Left** | Copy the selected folder entry or file change to the left. |
| **Alt+Right** | Copy the selected folder entry or file change to the right. |
| **Ctrl+Z** | Undo the last copy or buffer edit. After returning from the editor, each edited file is one undo step. |
| **Ctrl+S** | Save all modified entries in the current comparison. |

In a text diff, click a changed line, use the outline, or press **F7** to select a change. Without a selection, the copy shortcut uses the first change. For byte comparisons or a missing destination, it copies the whole file.

Copies and edits mark a file **Modified**. Saving checks for external changes before writing. Undo works after a save, too. Save again to write the restored version.

## Build and test

```sh
cargo build --locked --release
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

The release executable is `target/release/leandiff`. The app uses Linux directory descriptors and procfs to keep copy operations anchored inside the selected directories.

## License

LeanDiff is licensed under the [Apache License 2.0](LICENSE).

## Acknowledgments

Thank you to Wilfred Hughes and the Difftastic contributors for the syntax-aware diff engine that powers LeanDiff’s structural comparisons. LeanDiff uses the MIT-licensed library from GitComet’s vendored copy. [Difftastic](https://github.com/Wilfred/difftastic) · [GitComet integration](https://github.com/Auto-Explore/GitComet/tree/2a99519d75fa6a31a80d7b6379ff48a4f5481ed1/vendor/difftastic) · [Difftastic license and copyright notice](licenses/Difftastic-MIT.txt)

Thanks to the GPUI Kit contributors for the desktop components, text editor, and code themes used in LeanDiff. [GPUI Kit](https://gpui-kit.com/) · [Upstream theme files](https://github.com/longbridge/gpui-kit/tree/24bbe05a8345e463355792e6d070f2269aec2e7a/themes) · [GPUI Kit license](https://github.com/longbridge/gpui-kit/blob/24bbe05a8345e463355792e6d070f2269aec2e7a/LICENSE-APACHE)
