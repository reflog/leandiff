use super::layout::Layout;
use crate::{diff::FileView, fs::Slot};
use anyhow::Result;
use std::fs;

#[test]
fn folded_wrapped_and_unified_rows_keep_the_original_hunk_ranges() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = ["left.txt", "right.txt"].map(|p| dir.path().join(p));
    let unchanged = "same\n".repeat(12);
    for (p, value) in paths.iter().zip(["old", "new"]) {
        fs::write(
            p,
            format!("{unchanged}{value} 🦀\twith a long suffix\n{unchanged}{value} again"),
        )?;
    }
    let f = FileView::load(
        [Slot::standalone(&paths[0])?, Slot::standalone(&paths[1])?],
        [true; 2],
        256,
    )?;
    for unified in [false, true] {
        let layout = Layout::build(
            &f,
            &f.text,
            Some(3),
            [8, 8],
            true,
            unified,
            Default::default(),
        );
        assert_eq!(layout.jumps.len(), 2);
        assert_eq!(layout.rows[0].folded, 9);
        for (h, &index) in layout.jumps.iter().enumerate() {
            let row = &layout.rows[index];
            assert_eq!(row.hunk, Some(h));
            assert_eq!(row.source, f.text.hunks[h].0);
        }
        for side in 0..2 {
            let marked: Vec<_> = layout.change_bands[side]
                .iter()
                .cloned()
                .flatten()
                .collect();
            let expected: Vec<_> = layout
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    row.folded == 0 && row.sides[side].is_some() && f.text.rows[row.source].changed
                })
                .map(|(i, _)| i)
                .collect();
            assert_eq!(marked, expected);
            let parts: String = layout
                .rows
                .iter()
                .filter_map(|row| row.sides[side].as_ref())
                .filter(|s| s.line == 12)
                .map(|s| &f.docs[side].line(s.line)[s.range.clone()])
                .collect();
            assert_eq!(parts, f.docs[side].line(12));
        }
    }
    Ok(())
}
