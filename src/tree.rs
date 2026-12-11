use crate::filters::{FileFilters, Matching};
use crate::fs::{Directory, Item, Kind, Slot};
use crate::gitignore::IgnoreRules;
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

pub static COPY_LOCK: Mutex<()> = Mutex::new(());
pub type Entry = [Option<Item>; 2];
type Inventory = BTreeMap<PathBuf, Item>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Identical,
    Folder,
    Modified,
    LeftOnly,
    RightOnly,
    Conflict,
    Special,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Identical => "Identical",
            Self::Folder => "Folder",
            Self::Modified => "Modified",
            Self::LeftOnly => "Missing on right",
            Self::RightOnly => "Missing on left",
            Self::Conflict => "Type conflict",
            Self::Special => "Special file",
        }
    }

    pub fn differs(self) -> bool {
        !matches!(self, Self::Identical | Self::Folder)
    }
}

pub fn status(entry: &Entry) -> Status {
    match [&entry[0], &entry[1]] {
        [
            Some(Item {
                kind: Kind::Special,
                ..
            }),
            _,
        ]
        | [
            _,
            Some(Item {
                kind: Kind::Special,
                ..
            }),
        ] => Status::Special,
        [None, Some(_)] => Status::RightOnly,
        [Some(_), None] => Status::LeftOnly,
        [Some(l), Some(r)]
            if std::mem::discriminant(&l.kind) != std::mem::discriminant(&r.kind) =>
        {
            Status::Conflict
        }
        [Some(l), Some(r)] if l != r => Status::Modified,
        [
            Some(Item {
                kind: Kind::Folder, ..
            }),
            _,
        ] => Status::Folder,
        _ => Status::Identical,
    }
}

fn scan(
    dir: &Directory,
    prefix: &Path,
    out: &mut Inventory,
    rules: Option<&IgnoreRules>,
    scanned: &AtomicUsize,
) -> Result<()> {
    let scope = rules.map(|r| r.scope(prefix)).transpose()?;
    for child in fs::read_dir(dir.location())? {
        let child = child?;
        let name = child.file_name();
        let path = prefix.join(&name);
        if let (Some(scope), Some(rules)) = (&scope, rules)
            && scope.excludes(&rules.roots, &path, child.file_type()?.is_dir())
        {
            continue;
        }
        scanned.fetch_add(1, Ordering::Relaxed);
        let item = dir
            .item(&name)
            .with_context(|| path.display().to_string())?
            .context("An entry disappeared during the scan")?;
        if item.kind == Kind::Folder {
            scan(&dir.child(&name)?, &path, out, rules, scanned)?;
        }
        out.insert(path, item);
    }
    Ok(())
}

#[derive(Clone)]
pub struct Tree {
    pub roots: [PathBuf; 2],
    pub entries: BTreeMap<PathBuf, Entry>,
    pub changes: BTreeMap<PathBuf, usize>,
    aliases: [BTreeMap<PathBuf, PathBuf>; 2],
    rules: Option<Arc<IgnoreRules>>,
}

impl Tree {
    pub fn load(
        paths: [PathBuf; 2],
        respect_gitignore: bool,
        scanned: &AtomicUsize,
    ) -> Result<Self> {
        let [left, right] = paths;
        let canonical = |root: PathBuf| {
            root.canonicalize()
                .with_context(|| root.display().to_string())
        };
        let roots = [canonical(left)?, canonical(right)?];
        let rules = if respect_gitignore {
            Some(Arc::new(IgnoreRules::new(roots.clone())?))
        } else {
            None
        };
        let inventory = |root: PathBuf| -> Result<_> {
            let mut items = Inventory::new();
            scan(
                &Directory::open(&root)?,
                Path::new(""),
                &mut items,
                rules.as_deref(),
                scanned,
            )?;
            Ok(items)
        };
        let [left, right] = roots.clone();
        let [l, r] = std::thread::scope(|scope| -> Result<_> {
            let job = scope.spawn(|| inventory(left));
            let right = inventory(right)?;
            Ok([job.join().expect("folder scan panicked")?, right])
        })?;
        let mut entries = BTreeMap::<PathBuf, Entry>::new();
        for (i, inventory) in [l, r].into_iter().enumerate() {
            for (p, item) in inventory {
                entries.entry(p).or_default()[i] = Some(item);
            }
        }
        let mut changes = BTreeMap::new();
        for (p, entry) in &entries {
            if status(entry).differs() {
                for parent in p.ancestors() {
                    *changes.entry(parent.to_owned()).or_default() += 1;
                }
            }
        }
        Ok(Self {
            roots,
            entries,
            changes,
            aliases: Default::default(),
            rules,
        })
    }

    pub fn slots(&self, name: &Path) -> [Slot; 2] {
        std::array::from_fn(|i| Slot {
            root: self.roots[i].clone(),
            name: self.actual_name(name, i).to_owned(),
        })
    }

    pub fn excluded(&self, name: &Path, is_dir: bool) -> bool {
        self.rules
            .as_ref()
            .is_some_and(|r| r.excludes(name, is_dir))
    }

    pub fn actual_name<'a>(&'a self, row: &'a Path, side: usize) -> &'a Path {
        self.aliases[side].get(row).map_or(row, PathBuf::as_path)
    }

    pub fn swap(&mut self) {
        self.roots.swap(0, 1);
        self.aliases.swap(0, 1);
        for entry in self.entries.values_mut() {
            entry.swap(0, 1);
        }
    }

    // Pair siblings one directory at a time. Prefer exact spelling and only pair a
    // folded name when it has a single remaining candidate on each side.
    pub fn rematch(&self, matching: Matching) -> Self {
        type Children = BTreeMap<OsString, Item>;
        let mut dirs: [BTreeMap<PathBuf, Children>; 2] = Default::default();
        for (row, entry) in &self.entries {
            for (side, item) in entry.iter().enumerate() {
                if let Some(item) = item {
                    let actual = self.actual_name(row, side);
                    dirs[side]
                        .entry(actual.parent().unwrap().to_owned())
                        .or_default()
                        .insert(actual.file_name().unwrap().to_owned(), item.clone());
                }
            }
        }
        let mut result = Self {
            roots: self.roots.clone(),
            entries: Default::default(),
            changes: Default::default(),
            aliases: Default::default(),
            rules: self.rules.clone(),
        };
        let mut stack = vec![(PathBuf::new(), [PathBuf::new(), PathBuf::new()])];
        while let Some((parent, actual)) = stack.pop() {
            let mut left = dirs[0].remove(&actual[0]).unwrap_or_default();
            let mut right = dirs[1].remove(&actual[1]).unwrap_or_default();
            let mut pairs = Vec::new();
            left.retain(|name, item| {
                if let Some(r) = right.remove(name) {
                    pairs.push(([name.clone(), name.clone()], [Some(item.clone()), Some(r)]));
                    false
                } else {
                    true
                }
            });
            if matching != Matching::default() {
                let mut groups = BTreeMap::<OsString, [Vec<OsString>; 2]>::new();
                for (i, children) in [&left, &right].into_iter().enumerate() {
                    for name in children.keys() {
                        groups.entry(matching.key(name)).or_default()[i].push(name.clone());
                    }
                }
                for [l, r] in groups.values() {
                    if let ([l], [r]) = (l.as_slice(), r.as_slice()) {
                        pairs.push(([l.clone(), r.clone()], [left.remove(l), right.remove(r)]));
                    }
                }
            }
            for (i, children) in [left, right].into_iter().enumerate() {
                for (name, item) in children {
                    let mut entry = Entry::default();
                    entry[i] = Some(item);
                    pairs.push(([name.clone(), name], entry));
                }
            }
            for (names, entry) in pairs {
                let row = parent.join(&names[0]);
                let paths = std::array::from_fn(|i| actual[i].join(&names[i]));
                for (i, path) in paths.iter().enumerate() {
                    if path != &row {
                        result.aliases[i].insert(row.clone(), path.clone());
                    }
                }
                if entry.iter().flatten().any(|i| i.kind == Kind::Folder) {
                    stack.push((row.clone(), paths));
                }
                if status(&entry).differs() {
                    for p in row.ancestors() {
                        *result.changes.entry(p.to_owned()).or_default() += 1;
                    }
                }
                result.entries.insert(row, entry);
            }
        }
        result
    }

    pub fn apply_refresh(&mut self, updates: Vec<(PathBuf, Entry)>) {
        for (path, entry) in updates {
            let differs = status(&entry).differs();
            let old = if entry == [None, None] {
                self.entries.remove(&path)
            } else {
                self.entries.insert(path.clone(), entry)
            };
            if differs != old.as_ref().is_some_and(|e| status(e).differs()) {
                for parent in path.ancestors() {
                    let count = self.changes.entry(parent.to_owned()).or_default();
                    if differs {
                        *count += 1;
                    } else {
                        *count -= 1;
                    }
                }
            }
        }
    }

    pub fn visible(
        &self,
        filter: &str,
        query: &str,
        expanded: &BTreeSet<PathBuf>,
        options: &FileFilters,
    ) -> Vec<PathBuf> {
        let query = query.trim().to_lowercase();
        let mut keep = BTreeSet::new();
        for (p, entry) in &self.entries {
            let count = self.changes.get(p).copied().unwrap_or(0);
            let state = status(entry);
            if !options.allows_status(state) || !options.allows_path(p) {
                continue;
            }
            let matches = match filter {
                "All entries" => true,
                "Differences" => state.differs(),
                "Identical" => count == 0,
                label => status(entry).label() == label,
            };
            if matches
                && (query.is_empty()
                    || (0..2).any(|s| {
                        self.actual_name(p, s)
                            .to_string_lossy()
                            .to_lowercase()
                            .contains(&query)
                    }))
            {
                for parent in p.ancestors() {
                    if parent.as_os_str().is_empty() || !keep.insert(parent.to_owned()) {
                        break;
                    }
                }
            }
        }
        let mut children = BTreeMap::<&Path, Vec<PathBuf>>::new();
        for name in &keep {
            children
                .entry(name.parent().unwrap())
                .or_default()
                .push(name.clone());
        }
        let mut result = Vec::new();
        let mut stack = vec![PathBuf::new()];
        while let Some(p) = stack.pop() {
            if !p.as_os_str().is_empty() {
                result.push(p.clone());
                if query.is_empty() && !expanded.contains(&p) {
                    continue;
                }
            }
            if let Some(mut rows) = children.remove(p.as_path()) {
                rows.sort_by_key(|r| {
                    !self.entries[r]
                        .iter()
                        .flatten()
                        .any(|i| i.kind == Kind::Folder)
                });
                stack.extend(rows.into_iter().rev());
            }
        }
        result
    }

    pub fn disk_subtree(&self, selected: &Path, side: usize) -> Result<BTreeMap<PathBuf, Item>> {
        let slot = &self.slots(selected)[side];
        let mut actual = Inventory::new();
        if let Some(item) = slot.item()? {
            if item.kind == Kind::Folder {
                scan(
                    &slot.parent(false)?.child(slot.leaf())?,
                    &slot.name,
                    &mut actual,
                    self.rules.as_deref(),
                    &AtomicUsize::default(),
                )?;
            }
            actual.insert(slot.name.clone(), item);
        }
        Ok(actual)
    }
}
