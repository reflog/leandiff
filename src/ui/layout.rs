use crate::diff::{Diff, FileView};
use std::{collections::HashMap, ops::Range, rc::Rc};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Debug)]
pub struct Segment {
    pub line: usize,
    pub range: Range<usize>,
    pub indent: usize,
}

#[derive(Clone, Debug, Default)]
pub struct DisplayRow {
    pub source: usize,
    pub sides: [Option<Segment>; 2],
    pub folded: usize,
    pub hunk: Option<usize>,
}

#[derive(Default)]
pub struct Layout {
    pub rows: Vec<DisplayRow>,
    pub jumps: Vec<usize>,
    pub change_bands: Rc<[Vec<Range<usize>>; 2]>,
    pub max_columns: usize,
    pub advances: GlyphWidths,
}

#[derive(Default)]
pub struct GlyphWidths(HashMap<char, f32>);

impl GlyphWidths {
    pub fn measure(file: &FileView, advance: impl Fn(char) -> f32) -> Self {
        let mut widths = HashMap::new();
        for ch in file
            .docs
            .iter()
            .flat_map(|d| d.text.chars())
            .filter(|c| !c.is_control())
        {
            widths.entry(ch).or_insert_with(|| advance(ch));
        }
        Self(widths)
    }

    pub fn width(&self, ch: char) -> f32 {
        if ch == '\t' {
            4.
        } else {
            self.0
                .get(&ch)
                .copied()
                .unwrap_or_else(|| ch.width().unwrap_or(1) as f32)
        }
    }
}

fn segments(
    text: &str,
    line: usize,
    columns: usize,
    wrap: bool,
    max_columns: &mut usize,
    advances: &GlyphWidths,
) -> Vec<Segment> {
    let width = |ch| advances.width(ch);
    let total = text.chars().map(width).sum::<f32>().ceil() as usize;
    *max_columns = (*max_columns).max(total);
    if !wrap || total <= columns {
        return vec![Segment {
            line,
            range: 0..text.len(),
            indent: 0,
        }];
    }
    let continuation = (2 + text
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(width)
        .sum::<f32>()
        .ceil() as usize)
        .min(columns / 4)
        .min(12);
    let mut parts = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let indent = if start == 0 { 0 } else { continuation };
        let mut used = indent as f32;
        let mut end = text.len();
        let mut word_break = None;
        let mut has_text = false;
        for (byte, ch) in text[start..].char_indices() {
            if byte > 0 && used + width(ch) > columns as f32 {
                end = word_break.unwrap_or(start + byte);
                break;
            }
            used += width(ch);
            if ch.is_whitespace() && has_text {
                word_break = Some(start + byte + ch.len_utf8());
            }
            has_text |= !ch.is_whitespace();
        }
        parts.push(Segment {
            line,
            range: start..end,
            indent,
        });
        start = end;
    }
    parts
}

impl Layout {
    pub fn build(
        file: &FileView,
        diff: &Diff,
        context: Option<usize>,
        columns: [usize; 2],
        wrap: bool,
        unified: bool,
        advances: GlyphWidths,
    ) -> Self {
        let mut layout = Self {
            advances,
            ..Default::default()
        };
        let mut visible = vec![context.is_none(); diff.rows.len()];
        if let Some(context) = context {
            for (i, row) in diff.rows.iter().enumerate().filter(|(_, r)| r.changed) {
                let end = (i + context + 1).min(visible.len());
                visible[i.saturating_sub(context)..end].fill(row.changed);
            }
        }
        let mut i = 0;
        while i < visible.len() {
            if !visible[i] {
                let n = visible[i..].iter().take_while(|v| !**v).count();
                layout.rows.push(DisplayRow {
                    source: i,
                    folded: n,
                    ..Default::default()
                });
                i += n;
                continue;
            }
            let hunk = diff.hunks.binary_search_by_key(&i, |h| h.0).ok();
            let start = layout.rows.len();
            if let Some(h) = hunk {
                debug_assert_eq!(h, layout.jumps.len());
                layout.jumps.push(start);
            }
            if unified && diff.rows[i].changed {
                let end = i + diff.rows[i..].iter().take_while(|r| r.changed).count();
                for s in 0..2 {
                    for (j, row) in diff.rows.iter().enumerate().take(end).skip(i) {
                        if let Some(n) = row.lines[s] {
                            let mut pair = [None; 2];
                            pair[s] = Some(n);
                            layout.add(file, j, pair, columns, wrap);
                        }
                    }
                }
                i = end;
            } else {
                let mut lines = diff.rows[i].lines;
                if unified && lines[1].is_some() {
                    lines[0] = None;
                }
                layout.add(file, i, lines, columns, wrap);
                i += 1;
            }
            if let Some(row) = layout.rows.get_mut(start) {
                row.hunk = hunk;
            }
        }
        let mut bands = [Vec::<Range<usize>>::new(), Vec::new()];
        for (i, row) in layout.rows.iter().enumerate() {
            if row.folded > 0 || !diff.rows[row.source].changed {
                continue;
            }
            for (s, band) in bands.iter_mut().enumerate() {
                if row.sides[s].is_none() {
                    continue;
                }
                if let Some(last) = band.last_mut()
                    && last.end == i
                {
                    last.end += 1;
                } else {
                    band.push(i..i + 1);
                }
            }
        }
        layout.change_bands = Rc::new(bands);
        layout
    }

    fn add(
        &mut self,
        file: &FileView,
        source: usize,
        lines: [Option<usize>; 2],
        columns: [usize; 2],
        wrap: bool,
    ) {
        let mut sides: [Vec<_>; 2] = std::array::from_fn(|s| {
            lines[s]
                .map(|n| {
                    segments(
                        file.docs[s].line(n),
                        n,
                        columns[s],
                        wrap,
                        &mut self.max_columns,
                        &self.advances,
                    )
                })
                .unwrap_or_default()
        });
        let n = sides[0].len().max(sides[1].len());
        let [l, r] = &mut sides;
        let (mut l, mut r) = (l.drain(..), r.drain(..));
        self.rows.extend((0..n).map(|_| DisplayRow {
            source,
            sides: [l.next(), r.next()],
            ..Default::default()
        }));
    }
}
