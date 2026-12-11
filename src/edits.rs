use crate::{
    diff::{Document, FileView, Hunk},
    fs::{Item, Kind, Slot, copy_bytes, write_file, write_link},
    tree::{COPY_LOCK, Status, Tree, status},
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap, fs, io::Write, os::unix::fs::PermissionsExt, path::Path, sync::Arc,
};
use tempfile::{NamedTempFile, TempPath};

// Immutable snapshots can be shared by both panes and by consecutive undo entries.
// Spool regular files so byte comparisons do not need to fit in memory.
#[derive(Clone, Default)]
struct Version {
    item: Option<Item>,
    bytes: Option<Arc<TempPath>>,
}

impl Version {
    fn capture(slot: &Slot, expected: Option<&Item>) -> Result<Self> {
        let bytes = if let Some(item) = expected
            && matches!(item.kind, Kind::File { .. })
        {
            let input = slot.parent(false)?.regular(slot.leaf())?;
            let mode = input.metadata()?.permissions().mode() & 0o777;
            let mut temp = NamedTempFile::new()?;
            ensure!(
                mode == item.mode && copy_bytes(input, &mut temp)? == item.kind,
                "Changed on disk: {}",
                slot.path().display()
            );
            Some(Arc::new(temp.into_temp_path()))
        } else {
            ensure!(
                slot.item()?.as_ref() == expected,
                "Changed on disk: {}",
                slot.path().display()
            );
            None
        };
        Ok(Self {
            item: expected.cloned(),
            bytes,
        })
    }

    fn text(text: String, mode: u32) -> Result<Self> {
        let mut temp = NamedTempFile::new()?;
        temp.write_all(text.as_bytes())?;
        Ok(Self {
            item: Some(Item {
                mode,
                kind: Kind::File {
                    size: text.len() as u64,
                    digest: Sha256::digest(text.as_bytes()).into(),
                },
            }),
            bytes: Some(Arc::new(temp.into_temp_path())),
        })
    }

    fn backing(&self) -> Result<Slot> {
        Slot::standalone(self.bytes.as_ref().context("Missing file snapshot")?)
    }
}

#[derive(Clone)]
struct Tracked {
    saved: Option<Item>,
    current: Version,
}

#[derive(Clone, Default)]
pub struct Edits {
    files: BTreeMap<Slot, Tracked>,
    undo: Vec<Arc<Vec<(Slot, Version)>>>,
}

impl Edits {
    pub fn modified(&self, slot: &Slot) -> bool {
        self.files
            .get(slot)
            .is_some_and(|f| f.current.item != f.saved)
    }

    pub fn dirty(&self) -> bool {
        self.files.values().any(|f| f.current.item != f.saved)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(step) = self.undo.pop() {
            for (slot, old) in step.iter().rev() {
                self.files.get_mut(slot).unwrap().current = old.clone();
            }
        }
    }

    fn snapshot(&self, slot: &Slot, expected: Option<&Item>) -> Result<Version> {
        if let Some(f) = self.files.get(slot) {
            ensure!(
                f.current.item.as_ref() == expected,
                "Comparison changed. Reopen the file."
            );
            ensure!(
                slot.item()? == f.saved,
                "Changed on disk: {}",
                slot.path().display()
            );
            Ok(f.current.clone())
        } else {
            Version::capture(slot, expected)
        }
    }

    fn stage(&mut self, slot: Slot, old: Version, new: Version, step: &mut Vec<(Slot, Version)>) {
        if old.item != new.item {
            let f = self.files.entry(slot.clone()).or_insert_with(|| Tracked {
                saved: old.item.clone(),
                current: old.clone(),
            });
            f.current = new;
            step.push((slot, old));
        }
    }

    fn parents(&mut self, slot: &Slot, step: &mut Vec<(Slot, Version)>) -> Result<()> {
        let mut parents: Vec<_> = slot
            .name
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
        parents.reverse();
        for name in parents {
            let parent = Slot {
                root: slot.root.clone(),
                name: name.into(),
            };
            let item = match self.files.get(&parent) {
                Some(f) => f.current.item.clone(),
                None => parent.item()?,
            };
            if let Some(item) = item {
                ensure!(
                    item.kind == Kind::Folder,
                    "Expected a directory: {}",
                    parent.path().display()
                );
            } else {
                self.stage(
                    parent,
                    Version::default(),
                    Version {
                        item: Some(Item {
                            kind: Kind::Folder,
                            mode: 0o755,
                        }),
                        bytes: None,
                    },
                    step,
                );
            }
        }
        Ok(())
    }

    pub fn edit_text(&mut self, view: &FileView, side: usize, text: String) -> Result<()> {
        ensure!(!view.bytes, "Only text comparisons can be edited");
        let doc = &view.docs[side];
        if doc.text == text {
            return Ok(());
        }
        let slot = &view.slots[side];
        // The displayed bytes are the undo baseline. Save validates that baseline on disk.
        let old = if let Some(tracked) = self.files.get(slot) {
            ensure!(
                tracked.current.item == doc.item,
                "Comparison changed. Reopen the file."
            );
            tracked.current.clone()
        } else if let Some(item) = &doc.item {
            Version::text(doc.text.clone(), item.mode)?
        } else {
            Version::default()
        };
        ensure!(old.item == doc.item, "Buffer does not match the comparison");
        let mode = doc.item.as_ref().map_or(0o644, |i| i.mode);
        let new = Version::text(text, mode)?;
        let mut step = Vec::new();
        self.parents(slot, &mut step)?;
        self.stage(slot.clone(), old, new, &mut step);
        self.undo.push(Arc::new(step));
        Ok(())
    }

    pub fn copy_file(&mut self, view: &FileView, src: usize, hunk: Option<&Hunk>) -> Result<()> {
        let dst = 1 - src;
        let mut source = self.snapshot(&view.slots[src], view.docs[src].item.as_ref())?;
        let old = self.snapshot(&view.slots[dst], view.docs[dst].item.as_ref())?;
        let item = source.item.as_mut().context("The source is absent")?;
        item.mode = old.item.as_ref().map_or(item.mode, |i| i.mode);
        let new = match hunk {
            Some(h) => Version::text(view.merge_hunk(src, h)?, item.mode)?,
            None => source,
        };
        let mut step = Vec::new();
        self.parents(&view.slots[dst], &mut step)?;
        self.stage(view.slots[dst].clone(), old, new, &mut step);
        if !step.is_empty() {
            self.undo.push(Arc::new(step));
        }
        Ok(())
    }

    pub fn copy_entry(&mut self, tree: &Tree, selected: &Path, src: usize) -> Result<()> {
        let dst = 1 - src;
        let [a, b] = tree.slots(selected).map(|s| s.path());
        ensure!(
            !a.starts_with(&b) && !b.starts_with(&a),
            "Source and destination overlap"
        );
        ensure!(
            tree.entries[selected][src].is_some(),
            "The source is absent"
        );
        let mut actual = tree.disk_subtree(selected, src)?;
        let mut writes = Vec::new();
        for (path, entry) in tree
            .entries
            .range(selected.to_owned()..)
            .take_while(|(p, _)| p.starts_with(selected))
        {
            let slots = tree.slots(path);
            let expected = self
                .files
                .get(&slots[src])
                .map_or(&entry[src], |f| &f.saved);
            ensure!(
                actual.remove(&slots[src].name).as_ref() == expected.as_ref(),
                "Source changed on disk: {}",
                path.display()
            );
            let Some(source) = entry[src].as_ref() else {
                continue;
            };
            if tree.excluded(&slots[dst].name, source.kind == Kind::Folder) {
                continue;
            }
            ensure!(
                !matches!(status(entry), Status::Special | Status::Conflict),
                "Cannot copy {} ({})",
                path.display(),
                status(entry).label()
            );
            let saved = self
                .files
                .get(&slots[dst])
                .map_or(&entry[dst], |f| &f.saved);
            ensure!(
                &slots[dst].item()? == saved,
                "Destination changed on disk: {}",
                path.display()
            );
            if entry[dst].as_ref() != Some(source) {
                writes.push((
                    slots[dst].clone(),
                    self.snapshot(&slots[dst], entry[dst].as_ref())?,
                    self.snapshot(&slots[src], Some(source))?,
                ));
            }
        }
        ensure!(
            actual.is_empty(),
            "New source entries appeared. Compare again."
        );
        if !writes.is_empty() {
            let mut step = Vec::new();
            self.parents(&tree.slots(selected)[dst], &mut step)?;
            for (slot, old, new) in writes {
                self.stage(slot, old, new, &mut step);
            }
            self.undo.push(Arc::new(step));
        }
        Ok(())
    }

    pub fn load_file(
        &self,
        slots: [Slot; 2],
        present: [bool; 2],
        depth: usize,
    ) -> Result<FileView> {
        let load = |i: usize| -> Result<Document> {
            let Some(f) = self.files.get(&slots[i]) else {
                return Document::load(&slots[i], present[i]);
            };
            let mut doc = if f.current.item.is_some() {
                Document::load(&f.current.backing()?, true)?
            } else {
                Document::load(&slots[i], false)?
            };
            doc.item.clone_from(&f.current.item);
            Ok(doc)
        };
        let docs = Document::load_pair(load)?;
        FileView::from_documents(slots, docs, depth)
    }

    pub fn folder_view(&self, base: &Arc<Tree>, matching: crate::filters::Matching) -> Arc<Tree> {
        let mut tree = base.clone();
        if !self.files.is_empty() {
            self.refresh_tree(Arc::make_mut(&mut tree));
        }
        if matching != Default::default() {
            tree = Arc::new(tree.rematch(matching));
        }
        tree
    }

    pub fn refresh_tree(&self, tree: &mut Tree) {
        let mut updates = BTreeMap::new();
        for (slot, f) in &self.files {
            if let Some(side) = tree.roots.iter().position(|r| r == &slot.root) {
                if tree.excluded(
                    &slot.name,
                    f.current
                        .item
                        .as_ref()
                        .or(f.saved.as_ref())
                        .is_some_and(|i| i.kind == Kind::Folder),
                ) {
                    continue;
                }
                let entry = updates
                    .entry(slot.name.clone())
                    .or_insert_with(|| tree.entries.get(&slot.name).cloned().unwrap_or_default());
                entry[side].clone_from(&f.current.item);
            }
        }
        tree.apply_refresh(updates.into_iter().collect());
    }

    pub fn save(&mut self) -> Result<()> {
        let _lock = COPY_LOCK.lock().unwrap();
        let mut writes = Vec::new();
        let mut removes = Vec::new();
        for (slot, f) in &self.files {
            if f.current.item == f.saved {
                continue;
            }
            ensure!(
                slot.item()? == f.saved,
                "Changed on disk: {}",
                slot.path().display()
            );
            if f.current.item.is_some() {
                writes.push(slot.clone());
            } else {
                removes.push(slot.clone());
            }
        }
        let mut dirs = Vec::new();
        let result = (|| -> Result<()> {
            for slot in writes {
                let f = self.files.get_mut(&slot).unwrap();
                let item = f.current.item.as_ref().unwrap();
                match &item.kind {
                    Kind::File { .. } => {
                        write_file(&f.current.backing()?, &slot, item, f.saved.as_ref())?
                    }
                    Kind::Link(target) => write_link(&slot, target, f.saved.as_ref())?,
                    Kind::Folder => {
                        let dir = slot.prepare_directory(f.saved.as_ref(), item.mode)?;
                        dirs.push((slot, dir, item.clone()));
                        continue;
                    }
                    Kind::Special => bail!("Cannot save a special file"),
                }
                f.saved = Some(item.clone());
            }
            for slot in removes.into_iter().rev() {
                let f = self.files.get_mut(&slot).unwrap();
                let dir = slot.parent(false)?;
                ensure!(
                    dir.item(slot.leaf())? == f.saved,
                    "Changed on disk: {}",
                    slot.path().display()
                );
                let path = dir.location().join(slot.leaf());
                if f.saved.as_ref().is_some_and(|i| i.kind == Kind::Folder) {
                    fs::remove_dir(path)?;
                } else {
                    fs::remove_file(path)?;
                }
                f.saved = None;
            }
            Ok(())
        })();
        let mut mode_result = Ok(());
        for (slot, dir, item) in dirs.into_iter().rev() {
            let f = self.files.get_mut(&slot).unwrap();
            match dir.chmod(item.mode) {
                Ok(()) => f.saved = Some(item),
                Err(e) => {
                    f.saved = slot.item()?;
                    mode_result = Err(e);
                }
            }
        }
        result.and(mode_result)
    }
}
