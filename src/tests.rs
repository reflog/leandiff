use crate::{
    diff::{FileView, Hunk},
    edits::Edits,
    fs::Slot,
    tree::{Status, Tree, status},
};
use anyhow::Result;
use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

fn copy_file(file: &FileView, src: usize, hunk: Option<&Hunk>) -> Result<()> {
    let mut edits = Edits::default();
    edits.copy_file(file, src, hunk)?;
    edits.save()
}

fn copy_entry(tree: &Tree, selected: &Path, src: usize) -> Result<()> {
    let mut edits = Edits::default();
    edits.copy_entry(tree, selected, src)?;
    edits.save()
}

struct Pair {
    _dir: TempDir,
    roots: [PathBuf; 2],
}

#[test]
fn typed_changes_and_copies_share_undo_after_save() -> Result<()> {
    let p = Pair::new()?;
    let original = "α\r\nuntouched\r\n";
    let left = p.put(0, "test.txt", original)?;
    let right = p.put(1, "test.txt", "other")?;
    fs::set_permissions(&left, fs::Permissions::from_mode(0o750))?;
    let view = p.file("test.txt")?;
    let mut edits = Edits::default();
    edits.edit_text(&view, 0, original.into())?;
    assert!(!edits.can_undo());
    let typed = "β\r\nuntouched\r\nlast";
    edits.edit_text(&view, 0, typed.into())?;
    assert_eq!(fs::read_to_string(&left)?, original);
    let updated = edits.load_file(view.slots.clone(), [true; 2], 256)?;
    edits.copy_file(&updated, 0, None)?;
    edits.save()?;
    assert_eq!(fs::read_to_string(&right)?, typed);
    assert_eq!(fs::metadata(&left)?.permissions().mode() & 0o777, 0o750);
    edits.undo();
    edits.undo();
    edits.save()?;
    assert_eq!(fs::read_to_string(left)?, original);
    assert_eq!(fs::read_to_string(right)?, "other");
    Ok(())
}

#[test]
fn typed_buffer_keeps_draft_when_disk_changes() -> Result<()> {
    let p = Pair::new()?;
    let left = p.put(0, "a.txt", "original")?;
    p.put(1, "a.txt", "right")?;
    let view = p.file("a.txt")?;
    let mut edits = Edits::default();
    fs::write(&left, "external")?;
    edits.edit_text(&view, 0, String::new())?;
    assert!(edits.save().is_err());
    assert_eq!(fs::read_to_string(left)?, "external");
    assert!(
        edits.load_file(view.slots.clone(), [true; 2], 256)?.docs[0]
            .text
            .is_empty()
    );
    edits.undo();
    assert!(!edits.dirty());
    Ok(())
}

#[test]
fn gitignore_prunes_before_hashing_and_full_scan_restores_entries() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let p = Pair::new()?;
    p.put(0, ".gitignore", "/build/\n*.tmp\n")?;
    p.put(0, "src/.gitignore", "!keep.tmp\n")?;
    p.put(1, ".gitignore", "*.log\n")?;
    p.put(1, "src/keep.tmp", "visible")?;
    p.put(0, "src/hidden.log", "hidden by the other side")?;
    p.put(1, "src/nested/build/ok", "root-only pattern")?;
    p.put(1, "build/ignored.tmp", "ignored subtree")?;
    p.put(0, "build/sub/.gitignore", "!keep.tmp\n")?;
    p.put(0, "build/sub/keep.tmp", "still ignored")?;
    let count = AtomicUsize::default();
    let tree = Tree::load(p.roots.clone(), true, &count)?;
    assert_eq!(
        count.load(Ordering::Relaxed),
        tree.entries.values().flatten().flatten().count()
    );
    for path in ["build", "build/sub/keep.tmp", "src/hidden.log"] {
        assert!(!tree.entries.contains_key(Path::new(path)));
    }
    for path in ["src/keep.tmp", "src/nested/build/ok", "src/.gitignore"] {
        assert!(tree.entries.contains_key(Path::new(path)));
    }
    let full = Tree::load(p.roots.clone(), false, &count)?;
    assert!(full.entries.contains_key(Path::new("build/sub/keep.tmp")));
    assert!(full.entries.contains_key(Path::new("src/hidden.log")));
    Ok(())
}

#[test]
fn ignored_subtree_copy_and_undo_survive_switching_scan_mode() -> Result<()> {
    let p = Pair::new()?;
    p.put(1, ".gitignore", "*.cache\n")?;
    p.put(0, "src/a.txt", "keep")?;
    p.put(0, "src/a.cache", "left")?;
    let cache = p.put(1, "src/a.cache", "right")?;
    let filtered = p.tree()?;
    let mut edits = Edits::default();
    edits.copy_entry(&filtered, Path::new("src"), 0)?;
    edits.save()?;
    assert_eq!(fs::read_to_string(&cache)?, "right");
    let full = Tree::load(p.roots.clone(), false, &Default::default())?;
    edits.copy_entry(&full, Path::new("src/a.cache"), 0)?;
    let mut hidden = p.tree()?;
    edits.refresh_tree(&mut hidden);
    assert!(!hidden.entries.contains_key(Path::new("src/a.cache")));
    assert!(edits.dirty());
    edits.undo();
    assert!(!edits.dirty());
    Ok(())
}

#[test]
fn subfolder_comparison_inherits_repository_ignore_rules() -> Result<()> {
    let p = Pair::new()?;
    fs::create_dir(p.roots[0].join(".git"))?;
    p.put(0, ".gitignore", "/sub/cache/\n*.tmp\n")?;
    p.put(0, "sub/.gitignore", "!keep.tmp\n")?;
    p.put(1, "sub/cache/data", "ignored")?;
    p.put(1, "sub/keep.tmp", "visible")?;
    let tree = Tree::load(
        p.roots.each_ref().map(|r| r.join("sub")),
        true,
        &Default::default(),
    )?;
    assert!(tree.entries.contains_key(Path::new("keep.tmp")));
    assert!(!tree.entries.contains_key(Path::new("cache")));
    Ok(())
}

#[test]
fn filename_filters_compose_with_status_and_search() -> Result<()> {
    let p = Pair::new()?;
    for (name, data) in [
        (".git/config", "git"),
        ("sub/file.bak", "backup"),
        ("sub/item.bin", "bin"),
        ("sub/Photo.JPG", "media"),
        ("sub/.DS_Store", "meta"),
        ("sub/file.txt", "a"),
    ] {
        p.put(0, name, data)?;
    }
    p.put(1, "sub/file.txt", "b")?;
    for s in 0..2 {
        p.put(s, "same", "ok")?;
    }
    let tree = p.tree()?;
    let expanded = ["sub", ".git"].map(PathBuf::from).into_iter().collect();
    let mut opts = crate::filters::FileFilters::default();
    assert!(
        !tree
            .visible("All entries", "", &expanded, &opts)
            .contains(&"sub/Photo.JPG".into())
    );
    opts.names = [false; 5];
    opts.status = [false, false, true];
    assert_eq!(
        tree.visible("All entries", "file", &expanded, &opts),
        ["sub", "sub/file.txt"].map(PathBuf::from)
    );
    opts.status = [true, true, true];
    assert_eq!(
        tree.visible("All entries", "", &expanded, &opts),
        ["sub", "sub/file.txt", "same"].map(PathBuf::from)
    );
    opts.names[4] = true;
    assert_eq!(
        tree.visible("Differences", "photo", &expanded, &opts),
        ["sub", "sub/Photo.JPG"].map(PathBuf::from)
    );
    Ok(())
}

#[test]
fn normalized_pairs_preserve_real_names_and_undo_across_matching_modes() -> Result<()> {
    use crate::filters::Matching;
    use std::sync::Arc;
    let p = Pair::new()?;
    let l = "Café/README";
    let r = "cafe\u{301}/readme";
    p.put(0, l, "new")?;
    p.put(0, "Café/extra", "extra")?;
    p.put(1, r, "old")?;
    let base = Arc::new(p.tree()?);
    let rules = Matching {
        ignore_case: true,
        normalize: true,
    };
    let mut edits = Edits::default();
    let paired = edits.folder_view(&base, rules);
    assert_eq!(paired.entries.len(), 3);
    assert_eq!(paired.slots(Path::new(l))[1].name, Path::new(r));
    edits.copy_entry(&paired, Path::new("Café"), 0)?;
    let split = edits.folder_view(&base, Matching::default());
    assert!(split.entries[Path::new("cafe\u{301}/extra")][1].is_some());
    edits.undo();
    assert_eq!(
        edits.folder_view(&base, Matching::default()).entries,
        base.entries
    );
    edits.copy_entry(&paired, Path::new("Café"), 0)?;
    edits.save()?;
    assert_eq!(fs::read_to_string(p.roots[1].join(r))?, "new");
    assert!(!p.roots[1].join("Café").exists());
    let mut swap = (*edits.folder_view(&base, rules)).clone();
    swap.swap();
    assert_eq!(swap.slots(Path::new(l))[0].path(), p.roots[1].join(r));
    Ok(())
}

#[test]
fn case_collisions_pair_exact_names_and_preserve_ambiguous_entries() -> Result<()> {
    let p = Pair::new()?;
    for n in ["abc", "ABC", "aBc"] {
        p.put(0, n, "l")?;
    }
    for n in ["abc", "abC"] {
        p.put(1, n, "r")?;
    }
    let tree = p.tree()?.rematch(crate::filters::Matching {
        ignore_case: true,
        normalize: false,
    });
    assert_eq!(tree.entries.len(), 4);
    assert_eq!(
        tree.entries
            .values()
            .filter(|e| e.iter().all(Option::is_some))
            .count(),
        1
    );
    Ok(())
}

#[test]
#[ignore = "generates a large comparison fixture"]
fn large_comparisons() -> Result<()> {
    use std::{
        io::{Seek, SeekFrom, Write},
        time::Instant,
    };
    let p = Pair::new()?;
    let data = [42; 1024];
    for i in 0..10_000 {
        let name = format!("group{:02}/file{i:05}.txt", i % 100);
        p.put(0, &name, data)?;
        p.put(1, &name, if i % 10 == 0 { &[43; 1024] } else { &data })?;
    }
    let start = Instant::now();
    let tree = p.tree()?;
    assert_eq!(tree.entries.len(), 10_100);
    assert_eq!(tree.changes[Path::new("")], 1000);
    eprintln!("Folder scan, 10,000 files per side: {:?}", start.elapsed());
    let start = Instant::now();
    let expanded = (0..100)
        .map(|i| PathBuf::from(format!("group{i:02}")))
        .collect();
    assert_eq!(
        tree.visible("Differences", "", &expanded, &Default::default())
            .len(),
        1010
    );
    eprintln!("Filter 1,000 differences: {:?}", start.elapsed());
    let start = Instant::now();
    let rematched = tree.rematch(crate::filters::Matching {
        ignore_case: true,
        normalize: true,
    });
    assert_eq!(rematched.entries, tree.entries);
    eprintln!(
        "Re-pair 10,000 files with case folding and normalization: {:?}",
        start.elapsed()
    );
    for (side, root) in p.roots.iter().enumerate() {
        let mut file = fs::File::create(root.join("large.bin"))?;
        file.set_len(64 << 20)?;
        file.seek(SeekFrom::End(-1))?;
        file.write_all(&[side as u8])?;
    }
    let start = Instant::now();
    let file = p.file("large.bin")?;
    assert!(file.bytes && !file.equal());
    eprintln!(
        "Compare two 64 MiB files, last byte differs: {:?}",
        start.elapsed()
    );
    let text: String = (0..20_000).map(|i| format!("record {i}\n")).collect();
    p.put(0, "lines.txt", &text)?;
    p.put(1, "lines.txt", text.replace("record 9999\n", "changed\n"))?;
    let start = Instant::now();
    let file = p.file("lines.txt")?;
    assert_eq!(file.text.hunks.len(), 1);
    assert_eq!(file.text.hunks[0].1, [9999..10000, 9999..10000]);
    eprintln!("Interactive text diff, 20,000 lines: {:?}", start.elapsed());
    Ok(())
}

#[test]
fn copy_steps_survive_navigation_and_save_checkpoints() -> Result<()> {
    let p = Pair::new()?;
    let left = p.put(0, "x.txt", "a\nkeep\nb\n")?;
    let right = p.put(1, "x.txt", "A\nkeep\nB\n")?;
    let original = p.file("x.txt")?;
    let slots = original.slots.clone();
    let mut edits = Edits::default();
    edits.copy_file(&original, 0, Some(&original.text.hunks[0].1))?;
    let first = edits.load_file(slots.clone(), [true; 2], 256)?;
    assert_eq!(first.docs[1].text, "a\nkeep\nB\n");
    assert_eq!(fs::read_to_string(&right)?, "A\nkeep\nB\n");
    assert!(edits.modified(&slots[1]) && !edits.modified(&slots[0]));
    edits.copy_file(&first, 1, None)?;
    assert!(edits.modified(&slots[0]));
    edits.undo();
    assert!(!edits.modified(&slots[0]) && edits.modified(&slots[1]));
    edits.save()?;
    assert_eq!(fs::read_to_string(&right)?, first.docs[1].text);
    assert!(!edits.dirty() && edits.can_undo());
    edits.undo();
    assert!(edits.dirty() && !edits.can_undo());
    assert_eq!(fs::read_to_string(&right)?, first.docs[1].text);
    edits.save()?;
    assert_eq!(fs::read_to_string(left)?, original.docs[0].text);
    assert_eq!(fs::read_to_string(right)?, original.docs[1].text);
    Ok(())
}

#[test]
fn folder_copy_undo_restores_absence_links_and_bytes_as_one_step() -> Result<()> {
    let p = Pair::new()?;
    p.put(0, "dir/sub/blob", [0xff, 0])?;
    p.put(1, "dir/keep", "keep")?;
    symlink("sub/blob", p.roots[0].join("dir/link"))?;
    let mut tree = p.tree()?;
    let before = tree.entries.clone();
    let mut edits = Edits::default();
    edits.copy_entry(&tree, Path::new("dir"), 0)?;
    edits.refresh_tree(&mut tree);
    let blob = Path::new("dir/sub/blob");
    assert!(edits.load_file(tree.slots(blob), [true; 2], 256)?.equal());
    assert!(!p.roots[1].join(blob).exists());
    edits.undo();
    edits.refresh_tree(&mut tree);
    assert_eq!(tree.entries, before);
    assert!(!edits.can_undo() && !edits.dirty());
    edits.copy_entry(&tree, Path::new("dir"), 0)?;
    edits.save()?;
    assert_eq!(fs::read(p.roots[1].join(blob))?, [0xff, 0]);
    edits.undo();
    edits.save()?;
    assert_eq!(p.tree()?.entries, before);
    Ok(())
}

#[test]
fn save_conflict_keeps_edits_and_skips_all_writes() -> Result<()> {
    let p = Pair::new()?;
    p.put(0, "dir/a", "new")?;
    p.put(0, "dir/b", "new")?;
    let a = p.put(1, "dir/a", "old")?;
    let b = p.put(1, "dir/b", "old")?;
    let tree = p.tree()?;
    let mut edits = Edits::default();
    edits.copy_entry(&tree, Path::new("dir"), 0)?;
    fs::write(&b, "external")?;
    assert!(edits.save().is_err());
    assert!(edits.dirty() && edits.can_undo());
    assert_eq!(fs::read_to_string(a)?, "old");
    assert_eq!(fs::read_to_string(b)?, "external");
    Ok(())
}

impl Pair {
    fn tree(&self) -> Result<Tree> {
        Tree::load(self.roots.clone(), true, &Default::default())
    }

    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let roots = ["left", "right"].map(|s| dir.path().join(s));
        for root in &roots {
            fs::create_dir(root)?;
        }
        Ok(Self { _dir: dir, roots })
    }

    fn put(&self, side: usize, name: &str, data: impl AsRef<[u8]>) -> Result<PathBuf> {
        let p = self.roots[side].join(name);
        fs::create_dir_all(p.parent().unwrap())?;
        fs::write(&p, data)?;
        Ok(p)
    }

    fn file(&self, name: &str) -> Result<FileView> {
        FileView::load(
            self.roots.each_ref().map(|root| Slot {
                root: root.clone(),
                name: name.into(),
            }),
            [true, true],
            256,
        )
    }
}

#[test]
fn structural_alignment_and_unicode_tokens() -> Result<()> {
    let p = Pair::new()?;
    p.put(0, "main.go", "package main\nfunc α() int { return 12 }\n")?;
    p.put(
        1,
        "main.go",
        "package main\n\nfunc α() int {\n\treturn 12\n}\n",
    )?;
    let file = p.file("main.go")?;
    assert!(file.semantic.as_ref().unwrap().hunks.is_empty());
    assert!(!file.text.hunks.is_empty());
    p.put(
        1,
        "main.go",
        "package main\n\nfunc α() int {\n\treturn 27\n}\n",
    )?;
    let file = p.file("main.go")?;
    let diff = file.semantic.as_ref().unwrap();
    for (s, (count, token)) in [(2, "12"), (5, "27")].into_iter().enumerate() {
        let lines: Vec<_> = diff.rows.iter().filter_map(|row| row.lines[s]).collect();
        assert_eq!(lines, (0..count).collect::<Vec<_>>());
        let mut marked = String::new();
        for row in &diff.rows {
            for range in &row.marks[s] {
                let n = row.lines[s].unwrap();
                marked += &file.docs[s].line(n)[range.clone()];
                assert!(file.docs[s].colors[n].iter().any(|t| t.name == "number"
                    && t.range.start <= range.start
                    && t.range.end >= range.end));
            }
        }
        assert_eq!(marked, token);
    }
    Ok(())
}

#[test]
fn depth_limit_falls_back_to_text() -> Result<()> {
    let p = Pair::new()?;
    for i in 0..2 {
        p.put(
            i,
            "a.json",
            format!("{}{i}{}", "[".repeat(90), "]".repeat(90)),
        )?;
    }
    let f = p.file("a.json")?;
    assert!(f.semantic.is_some());
    let shallow = FileView::load(f.slots, [true; 2], 64)?;
    assert!(shallow.semantic.is_none() && shallow.note.contains("NestingLimit"));
    Ok(())
}

#[test]
fn copy_uses_original_crlf_bytes_and_rejects_stale_views() -> Result<()> {
    let p = Pair::new()?;
    p.put(0, "a.txt", "insert\r\nkeep\r\nnew")?;
    let dst = p.put(1, "a.txt", "keep\r\nold")?;
    let f = p.file("a.txt")?;
    assert!(f.semantic.is_none());
    assert_eq!(f.text.hunks.len(), 2);
    copy_file(&f, 0, Some(&f.text.hunks[0].1))?;
    assert_eq!(fs::read_to_string(&dst)?, "insert\r\nkeep\r\nold");
    assert!(copy_file(&f, 0, None).is_err());
    assert!(copy_file(&f, 1, None).is_err());
    copy_file(&p.file("a.txt")?, 1, None)?;
    assert!(p.file("a.txt")?.equal());
    Ok(())
}

#[test]
fn deletion_and_unterminated_insertion() -> Result<()> {
    let p = Pair::new()?;
    p.put(0, "a.txt", "α\r\nC")?;
    let dst = p.put(1, "a.txt", "α\r\nB\r\nC")?;
    let f = p.file("a.txt")?;
    copy_file(&f, 0, Some(&f.text.hunks[0].1))?;
    assert_eq!(fs::read_to_string(&dst)?, "α\r\nC");
    copy_file(&f, 0, Some(&[1..3, 1..2])).unwrap_err();
    let f = p.file("a.txt")?;
    copy_file(&f, 0, Some(&[1..2, 1..1]))?;
    assert_eq!(fs::read_to_string(dst)?, "α\r\nC\r\nC");
    Ok(())
}

#[test]
fn byte_mode_handles_size_encoding_and_missing_parents() -> Result<()> {
    let p = Pair::new()?;
    p.put(0, "sub/data", [0xff, 0, 10])?;
    let t = p.tree()?;
    let f = FileView::load(t.slots(Path::new("sub/data")), [true, false], 256)?;
    assert!(f.bytes && !f.equal());
    let mut edits = Edits::default();
    edits.copy_file(&f, 0, None)?;
    let mut t = t;
    edits.refresh_tree(&mut t);
    assert!(!p.roots[1].join("sub").exists());
    edits.save()?;
    assert!(copy_file(&f, 0, None).is_err());
    assert_eq!(t.entries, p.tree()?.entries);
    assert!(
        t.visible("Differences", "", &BTreeSet::new(), &Default::default())
            .is_empty()
    );
    assert!(p.file("sub/data")?.equal());
    for data in [vec![b'a'; (2 << 20) + 1], vec![b'\n'; 30_001]] {
        p.put(1, "sub/data", data)?;
        let f = p.file("sub/data")?;
        assert!(f.bytes && f.docs[1].text.is_empty());
        copy_file(&f, 1, None)?;
        assert!(p.file("sub/data")?.equal());
    }
    Ok(())
}

#[test]
fn merge_subtree_preserves_modes_links_and_destination_only_entries() -> Result<()> {
    let p = Pair::new()?;
    let tool = p.put(0, "a/tool", "new")?;
    fs::set_permissions(tool, fs::Permissions::from_mode(0o751))?;
    p.put(0, "a/sub/blob", [0, 0xff])?;
    p.put(0, "a-sibling/outside", "ignore")?;
    p.put(1, "a/tool", "old")?;
    p.put(1, "a/keep", "keep")?;
    fs::create_dir(p.roots[0].join("a/empty"))?;
    for (i, target) in ["../somewhere", "old-target"].into_iter().enumerate() {
        symlink(target, p.roots[i].join("a/link"))?;
    }
    let t = p.tree()?;
    copy_entry(&t, Path::new("a"), 0)?;
    assert_eq!(fs::read(p.roots[1].join("a/sub/blob"))?, [0, 255]);
    assert_eq!(fs::read(p.roots[1].join("a/tool"))?, b"new");
    assert_eq!(
        fs::metadata(p.roots[1].join("a/tool"))?
            .permissions()
            .mode()
            & 0o777,
        0o751
    );
    assert_eq!(
        fs::read_link(p.roots[1].join("a/link"))?,
        Path::new("../somewhere")
    );
    assert!(p.roots[1].join("a/empty").is_dir());
    assert!(p.roots[1].join("a/keep").exists());
    assert!(!p.roots[1].join("a-sibling").exists());
    Ok(())
}

#[test]
fn subtree_preflight_checks_both_snapshots_before_first_write() -> Result<()> {
    let p = Pair::new()?;
    p.put(0, "dir/a", "new")?;
    p.put(0, "dir/b", "new")?;
    let dest = p.put(1, "dir/a", "old")?;
    let t = p.tree()?;
    p.put(1, "dir/b", "unexpected")?;
    assert!(copy_entry(&t, Path::new("dir"), 0).is_err());
    assert_eq!(fs::read(&dest)?, b"old");
    let t = p.tree()?;
    p.put(0, "dir/c", "unexpected")?;
    assert!(copy_entry(&t, Path::new("dir"), 0).is_err());
    assert_eq!(fs::read(dest)?, b"old");
    Ok(())
}

#[test]
fn replaced_directory_cannot_redirect_a_copy() -> Result<()> {
    let p = Pair::new()?;
    p.put(0, "dir/file", "new")?;
    p.put(1, "dir/file", "old")?;
    let t = p.tree()?;
    let f = p.file("dir/file")?;
    fs::rename(p.roots[1].join("dir"), p.roots[1].join("elsewhere"))?;
    symlink("elsewhere", p.roots[1].join("dir"))?;
    assert!(copy_file(&f, 0, None).is_err());
    assert!(copy_entry(&t, Path::new("dir/file"), 0).is_err());
    assert_eq!(fs::read(p.roots[1].join("elsewhere/file"))?, b"old");
    Ok(())
}

#[test]
fn filters_keep_ancestors_and_distinguish_type_conflicts() -> Result<()> {
    let p = Pair::new()?;
    for s in 0..2 {
        p.put(s, "sub/same", "same")?;
    }
    p.put(0, "sub/add", "new")?;
    p.put(0, "conflict", "file")?;
    fs::create_dir(p.roots[1].join("conflict"))?;
    let t = p.tree()?;
    assert_eq!(
        t.visible(
            "Missing on right",
            "ADD",
            &BTreeSet::new(),
            &Default::default()
        ),
        ["sub", "sub/add"].map(PathBuf::from)
    );
    assert!(status(&t.entries[Path::new("conflict")]) == Status::Conflict);
    assert!(copy_entry(&t, Path::new("conflict"), 0).is_err());
    Ok(())
}
