use crate::fs::{Item, Kind, Slot};
use anyhow::{Context, Result, bail, ensure};
use difftastic::api::{self, AlignedLine, ChunkLine, Comparison, Input, LineRanges};
use sha2::{Digest, Sha256};
use similar::{Algorithm, TextDiff};
use std::{
    io::Read,
    ops::Range,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::LazyLock,
    time::{Duration, Instant},
};
use syntect::{
    highlighting::{HighlightState, Highlighter, RangedHighlightIterator},
    parsing::{ParseState, ScopeStack, SyntaxSet},
};

const VIEW_BYTES: usize = 2 << 20;
const VIEW_LINES: usize = 30_000;
static SYNTAX: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

#[derive(Clone)]
pub struct SyntaxToken {
    pub range: Range<usize>,
    pub foreground: [u32; 2],
}

#[derive(Clone)]
pub struct Document {
    pub item: Option<Item>,
    pub text: String,
    offsets: Vec<usize>,
    pub colors: Vec<Vec<SyntaxToken>>,
    pub note: Option<&'static str>,
}

impl Document {
    pub fn load_pair(load: impl Fn(usize) -> Result<Self> + Sync) -> Result<[Self; 2]> {
        std::thread::scope(|scope| {
            let left = scope.spawn(|| load(0));
            let right = load(1)?;
            Ok([left.join().expect("file read panicked")?, right])
        })
    }

    pub(crate) fn load(slot: &Slot, present: bool) -> Result<Self> {
        let mut doc = Self {
            item: None,
            text: String::new(),
            offsets: vec![0],
            colors: vec![],
            note: None,
        };
        if !present {
            return Ok(doc);
        }
        let mut file = slot
            .parent(false)?
            .regular(slot.leaf())
            .with_context(|| slot.path().display().to_string())?;
        let mode = file.metadata()?.permissions().mode() & 0o777;
        let mut bytes = Vec::new();
        Read::by_ref(&mut file)
            .take((VIEW_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        let mut hash = Sha256::new();
        hash.update(&bytes);
        let size = bytes.len() as u64 + std::io::copy(&mut file, &mut hash)?;
        doc.item = Some(Item {
            mode,
            kind: Kind::File {
                size,
                digest: hash.finalize().into(),
            },
        });
        if bytes.len() > VIEW_BYTES || bytes.iter().filter(|b| **b == b'\n').count() > VIEW_LINES {
            doc.note = Some("File exceeds the interactive limit of 2 MiB or 30,000 lines.");
        } else if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
            doc.note = Some("Binary or non-UTF-8 content.");
        } else {
            doc.text = String::from_utf8(bytes)?;
            for line in doc.text.split_inclusive('\n') {
                doc.offsets.push(doc.offsets.last().unwrap() + line.len());
            }
        }
        Ok(doc)
    }

    fn colorize(&mut self, path: &Path) {
        let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let syntax = SYNTAX
            .find_syntax_by_extension(filename)
            .or_else(|| {
                path.extension()
                    .and_then(|s| SYNTAX.find_syntax_by_extension(s.to_str()?))
            })
            .or_else(|| SYNTAX.find_syntax_by_first_line(self.text.lines().next().unwrap_or("")));
        let Some(syntax) = syntax else { return };
        let mut parser = ParseState::new(syntax);
        let [light, dark] = crate::syntax::THEMES.each_ref().map(Highlighter::new);
        let mut light_state = HighlightState::new(&light, ScopeStack::new());
        let mut dark_state = HighlightState::new(&dark, ScopeStack::new());
        for line in self.text.split_inclusive('\n') {
            let mut colors = vec![];
            if line.len() <= 16_384
                && let Ok(ops) = parser.parse_line(line, &SYNTAX)
            {
                let mut a = RangedHighlightIterator::new(&mut light_state, &ops, line, &light);
                let mut b = RangedHighlightIterator::new(&mut dark_state, &ops, line, &dark);
                // Both palettes follow the same parser operations, including end-of-line pops.
                while let (Some((l, _, range)), Some((d, _, _))) = (a.next(), b.next()) {
                    let foreground = [l.foreground, d.foreground]
                        .map(|c| u32::from_be_bytes([0, c.r, c.g, c.b]));
                    colors.push(SyntaxToken { range, foreground });
                }
            }
            self.colors.push(colors);
        }
    }

    pub fn lines(&self) -> usize {
        self.offsets.len() - 1
    }
    pub fn offset(&self, n: usize) -> usize {
        self.offsets[n]
    }
    pub fn line(&self, n: usize) -> &str {
        let s = &self.text[self.offsets[n]..self.offsets[n + 1]];
        s.strip_suffix("\r\n")
            .or_else(|| s.strip_suffix('\n'))
            .unwrap_or(s)
    }
}

pub type Pair = [Option<usize>; 2];
pub type Hunk = [Range<usize>; 2];

#[derive(Clone)]
pub struct Row {
    pub lines: Pair,
    pub changed: bool,
    pub marks: [Vec<Range<usize>>; 2],
}

#[derive(Clone, Default)]
pub struct Diff {
    pub rows: Vec<Row>,
    pub hunks: Vec<(usize, Hunk)>,
}

impl Diff {
    fn from_rows(rows: Vec<Row>) -> Self {
        let mut hunks: Vec<(usize, Hunk)> = vec![];
        let mut next = [0; 2];
        for (i, row) in rows.iter().enumerate() {
            if row.changed && (i == 0 || !rows[i - 1].changed) {
                hunks.push((i, next.map(|n| n..n)));
            }
            for (s, line) in row.lines.iter().enumerate() {
                next[s] += usize::from(line.is_some());
                if row.changed {
                    hunks.last_mut().unwrap().1[s].end = next[s];
                }
            }
        }
        Self { rows, hunks }
    }
}

fn zip_ranges(ranges: Hunk) -> impl Iterator<Item = Pair> {
    let [l, r] = ranges;
    (0..l.len().max(r.len())).map(move |i| {
        [
            (i < l.len()).then_some(l.start + i),
            (i < r.len()).then_some(r.start + i),
        ]
    })
}

fn text_diff(docs: &[Document; 2]) -> Diff {
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .timeout(Duration::from_secs(2))
        .diff_lines(&docs[0].text, &docs[1].text);
    let mut rows = vec![];
    for op in diff.ops() {
        for lines in zip_ranges([op.old_range(), op.new_range()]) {
            rows.push(Row {
                lines,
                changed: op.tag() != similar::DiffTag::Equal,
                marks: Default::default(),
            });
        }
    }
    Diff::from_rows(rows)
}

fn semantic_diff(
    path: &Path,
    docs: &[Document; 2],
    text: &Diff,
    depth: usize,
) -> Result<(Diff, String)> {
    let input = Input {
        path,
        old: &docs[0].text,
        new: &docs[1].text,
    };
    let deadline = Instant::now() + Duration::from_secs(8);
    let result = api::compare(input, depth, &|| Instant::now() >= deadline)
        .map_err(|_| anyhow::anyhow!("Structural comparison timed out"))?;
    let mut marks = docs.each_ref().map(|d| vec![Vec::new(); d.lines()]);
    let mut pairs = Vec::new();
    let mut language = String::new();
    match result {
        Comparison::Fallback(reason) => bail!("Structural comparison unavailable ({reason:?})"),
        Comparison::Unchanged => (),
        Comparison::Created { language: lang } | Comparison::Deleted { language: lang } => {
            language = lang.into();
            for s in 0..2 {
                for (n, line) in marks[s].iter_mut().enumerate() {
                    line.push(0..docs[s].line(n).len());
                }
            }
        }
        Comparison::Changed(changes) => {
            language = changes.language.into();
            let mut add = |s: usize, line: LineRanges| -> Result<()> {
                let n = line.line as usize;
                let dest = marks[s].get_mut(n).context("Invalid structural line")?;
                for range in line.ranges {
                    let range = range.start as usize..range.end as usize;
                    ensure!(
                        docs[s].line(n).get(range.clone()).is_some(),
                        "Invalid structural token range"
                    );
                    dest.push(range);
                }
                Ok(())
            };
            for chunk in changes.chunks.into_iter().flatten() {
                match chunk {
                    ChunkLine::Both { old, new } => {
                        add(0, old)?;
                        add(1, new)?;
                    }
                    ChunkLine::Old(old) => add(0, old)?,
                    ChunkLine::New(new) => add(1, new)?,
                }
            }
            let mut next = [0; 2];
            for line in changes.aligned_lines {
                let pair = match line {
                    AlignedLine::Both { old, new } => [Some(old), Some(new)],
                    AlignedLine::Old(old) => [Some(old), None],
                    AlignedLine::New(new) => [None, Some(new)],
                }
                .map(|n| n.map(|n| n as usize));
                let stop = [pair[0].unwrap_or(next[0]), pair[1].unwrap_or(next[1])];
                for s in 0..2 {
                    ensure!(
                        stop[s] >= next[s] && pair[s].is_none_or(|n| n < docs[s].lines()),
                        "Invalid structural alignment"
                    );
                }
                pairs.extend(zip_ranges([next[0]..stop[0], next[1]..stop[1]]));
                pairs.push(pair);
                next = [
                    stop[0] + usize::from(pair[0].is_some()),
                    stop[1] + usize::from(pair[1].is_some()),
                ];
            }
            pairs.extend(zip_ranges([
                next[0]..docs[0].lines(),
                next[1]..docs[1].lines(),
            ]));
        }
    }
    if pairs.is_empty() {
        pairs.extend(text.rows.iter().map(|r| r.lines));
    }
    let rows = pairs
        .into_iter()
        .map(|lines| {
            let marks = std::array::from_fn(|s| {
                lines[s]
                    .map(|n| std::mem::take(&mut marks[s][n]))
                    .unwrap_or_default()
            });
            Row {
                lines,
                changed: marks.iter().any(|m| !m.is_empty()),
                marks,
            }
        })
        .collect();
    Ok((Diff::from_rows(rows), language))
}

#[derive(Clone)]
pub struct FileView {
    pub slots: [Slot; 2],
    pub docs: [Document; 2],
    pub text: Diff,
    pub semantic: Option<Diff>,
    pub language: String,
    pub note: String,
    pub bytes: bool,
}

impl FileView {
    pub fn swap(&mut self) {
        self.slots.swap(0, 1);
        self.docs.swap(0, 1);
        for diff in std::iter::once(&mut self.text).chain(self.semantic.iter_mut()) {
            for row in &mut diff.rows {
                row.lines.swap(0, 1);
                row.marks.swap(0, 1);
            }
            for (_, hunk) in &mut diff.hunks {
                hunk.swap(0, 1);
            }
        }
    }

    pub fn load(slots: [Slot; 2], present: [bool; 2], depth: usize) -> Result<Self> {
        let docs = Document::load_pair(|i| Document::load(&slots[i], present[i]))?;
        Self::from_documents(slots, docs, depth)
    }

    pub fn from_documents(slots: [Slot; 2], mut docs: [Document; 2], depth: usize) -> Result<Self> {
        let reason = docs.iter().find_map(|d| d.note);
        let mut note = reason.unwrap_or("").to_string();
        let mut language = String::new();
        let mut text = Diff::default();
        let mut semantic = None;
        if reason.is_none() {
            text = text_diff(&docs);
            if docs.iter().all(|d| d.item.is_some()) {
                match semantic_diff(&slots[1].name, &docs, &text, depth) {
                    Ok((diff, lang)) => {
                        semantic = Some(diff);
                        language = lang;
                    }
                    Err(e) => note = format!("{e}. Showing text comparison."),
                }
            }
            for s in 0..2 {
                docs[s].colorize(&slots[s].name);
            }
        }
        Ok(Self {
            slots,
            docs,
            text,
            semantic,
            language,
            note,
            bytes: reason.is_some(),
        })
    }

    pub fn equal(&self) -> bool {
        matches!((&self.docs[0].item, &self.docs[1].item), (Some(l),Some(r)) if l.kind == r.kind)
    }

    pub fn merge_hunk(&self, src: usize, h: &Hunk) -> Result<String> {
        let dst = 1 - src;
        ensure!(!self.bytes, "Byte comparisons have no hunks");
        let slice = |side: usize| -> Result<Range<usize>> {
            let r = &h[side];
            let offsets = &self.docs[side].offsets;
            ensure!(r.start <= r.end && r.end < offsets.len(), "Invalid hunk");
            Ok(offsets[r.start]..offsets[r.end])
        };
        let insert = &self.docs[src].text[slice(src)?];
        let dest = &self.docs[dst].text;
        let r = slice(dst)?;
        let prefix = &dest[..r.start];
        let suffix = &dest[r.end..];
        let eol = if dest.contains("\r\n") { "\r\n" } else { "\n" };
        let boundary = |a: &str, b: &str| {
            if !a.is_empty() && !a.ends_with('\n') && !b.is_empty() {
                eol
            } else {
                ""
            }
        };
        Ok(format!(
            "{prefix}{}{insert}{}{suffix}",
            boundary(prefix, insert),
            boundary(insert, suffix)
        ))
    }
}
