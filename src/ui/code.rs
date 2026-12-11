use super::{layout::Segment, workspace::Workspace, *};
use crate::diff::{Document, Row};
use similar::{ChangeTag, TextDiff};
use std::{ops::Range, rc::Rc, time::Duration};

pub fn inline_marks(row: &Row, docs: &[Document; 2], mode: usize) -> [Vec<Range<usize>>; 2] {
    let mut marks = [vec![], vec![]];
    if !row.changed || mode == 2 {
        return marks;
    }
    let [Some(l), Some(r)] = row.lines else {
        return marks;
    };
    let (a, b) = (docs[0].line(l), docs[1].line(r));
    if a.len() + b.len() > 16_384 {
        return marks;
    }
    let mut config = TextDiff::configure();
    config.timeout(Duration::from_millis(12));
    let diff = if mode == 0 {
        config.diff_words(a, b)
    } else {
        config.diff_chars(a, b)
    };
    let mut pos = [0; 2];
    for edit in diff.iter_all_changes() {
        let n = edit.value().len();
        match edit.tag() {
            ChangeTag::Equal => {
                pos[0] += n;
                pos[1] += n;
            }
            tag => {
                let s = usize::from(tag == ChangeTag::Insert);
                marks[s].push(pos[s]..pos[s] + n);
                pos[s] += n;
            }
        }
    }
    marks
}

pub struct CodeStyle<'a> {
    pub marks: &'a [Range<usize>],
    pub whitespace: bool,
    pub skip: usize,
    pub columns: usize,
}

pub fn code_text(
    w: &Workspace,
    doc: &Document,
    seg: &Segment,
    side: usize,
    style: CodeStyle<'_>,
    cx: &Context<Workspace>,
) -> Div {
    let line = doc.line(seg.line);
    let start = doc.offset(seg.line);
    let colors = doc
        .colors
        .get(seg.line)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let selection = w
        .viewer
        .selection
        .filter(|s| s.0 == side)
        .map(|(_, a, b)| a.min(b)..a.max(b));
    let mut text = " ".repeat(seg.indent);
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = vec![];
    let mut offsets = vec![];
    let mut column = seg.indent as f32;
    let theme = themes::current(cx);
    let mut syntax_style = HighlightStyle::default();
    let mut style_end = 0;
    for (offset, ch) in line[seg.range.clone()].char_indices() {
        let at = seg.range.start + offset;
        if column >= (style.skip + style.columns) as f32 {
            break;
        }
        column += w.viewer.layout.advances.width(ch);
        if column <= style.skip as f32 {
            continue;
        }
        let display = match ch {
            '\t' if style.whitespace => "→   ",
            '\t' => "    ",
            ' ' if style.whitespace => "·",
            _ => "",
        };
        let begin = text.len();
        offsets.push((begin, start + at));
        if display.is_empty() {
            text.push(ch);
        } else {
            text.push_str(display);
        }
        if at >= style_end {
            let next = colors.get(colors.partition_point(|token| token.range.end <= at));
            match next {
                Some(token) if token.range.contains(&at) => {
                    syntax_style = theme
                        .highlight_theme
                        .style
                        .syntax
                        .style(token.name)
                        .unwrap_or_default();
                    style_end = token.range.end;
                }
                next => {
                    syntax_style = HighlightStyle::default();
                    style_end = next.map_or(line.len(), |t| t.range.start);
                }
            }
        }
        let changed = style
            .marks
            .get(style.marks.partition_point(|r| r.end <= at))
            .is_some_and(|r| r.contains(&at));
        let selected = selection
            .as_ref()
            .is_some_and(|r| r.contains(&(start + at)));
        let paint = HighlightStyle {
            background_color: if selected {
                Some(theme.selection)
            } else if changed {
                Some(diff_color(side, theme).opacity(0.30))
            } else {
                None
            },
            ..syntax_style
        };
        if let Some((r, prev)) = highlights.last_mut()
            && *prev == paint
        {
            r.end = text.len();
        } else {
            highlights.push((begin..text.len(), paint));
        }
    }
    let end = offsets
        .last()
        .map(|(_, a)| a + doc.text[*a..].chars().next().unwrap().len_utf8())
        .unwrap_or(start + seg.range.end);
    offsets.push((text.len(), end));
    let offsets = Rc::new(offsets);
    let styled = StyledText::new(text).with_highlights(highlights);
    let layout = styled.layout().clone();
    let position = move |p| {
        let i = layout.index_for_position(p).unwrap_or_else(|i| i);
        offsets[offsets.partition_point(|(b, _)| *b <= i).saturating_sub(1)].1
    };
    let drag = position.clone();
    half()
        .h_full()
        .cursor_text()
        .whitespace_nowrap()
        .font_family(cx.global::<fonts::CodeFont>().family(cx))
        .text_size(px(f32::from(cx.global::<fonts::CodeFont>().size)))
        .child(styled)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |w, e: &MouseDownEvent, win, cx| {
                win.focus(&w.focus, cx);
                let p = position(e.position);
                w.viewer.selection = Some((side, p, p));
                if e.click_count == 2 {
                    w.start_buffer(side, p, win, cx);
                    cx.stop_propagation();
                }
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |w, e: &MouseMoveEvent, _, cx| {
            if e.pressed_button == Some(MouseButton::Left)
                && let Some((s, _, head)) = &mut w.viewer.selection
                && *s == side
            {
                let p = drag(e.position);
                if p != *head {
                    *head = p;
                    cx.notify();
                }
            }
        }))
}
