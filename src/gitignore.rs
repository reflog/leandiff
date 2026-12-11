use crate::fs::{Directory, Slot};
use anyhow::{Context, Result};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

// Each side has its own precedence chain. An exclusion on either side keeps
// the corresponding relative path out of the comparison on both sides.
#[derive(Clone, Default)]
pub struct Scope([Vec<Arc<Gitignore>>; 2]);

impl Scope {
    pub fn excludes(&self, roots: &[PathBuf; 2], path: &Path, is_dir: bool) -> bool {
        self.0.iter().zip(roots).any(|(rules, root)| {
            if rules.is_empty() {
                return false;
            }
            let path = root.join(path);
            rules
                .iter()
                .rev()
                .map(|rule| rule.matched(&path, is_dir))
                .find(|m| !m.is_none())
                .is_some_and(|m| m.is_ignore())
        })
    }
}

pub struct IgnoreRules {
    pub roots: [PathBuf; 2],
    inherited: Scope,
    scopes: Mutex<BTreeMap<PathBuf, Arc<Scope>>>,
}

impl IgnoreRules {
    pub fn new(roots: [PathBuf; 2]) -> Result<Self> {
        let mut inherited = Scope::default();
        for (i, root) in roots.iter().enumerate() {
            if let Some(repo) = root.ancestors().find(|p| p.join(".git").exists()) {
                let parents: Vec<_> = root
                    .ancestors()
                    .skip(1)
                    .take_while(|p| p.starts_with(repo))
                    .collect();
                for parent in parents.into_iter().rev() {
                    if let Some(rule) = read_rules(&Directory::open(parent)?, parent)? {
                        inherited.0[i].push(Arc::new(rule));
                    }
                }
            }
        }
        Ok(Self {
            roots,
            inherited,
            scopes: Default::default(),
        })
    }

    pub fn scope(&self, path: &Path) -> Result<Arc<Scope>> {
        if let Some(scope) = self.scopes.lock().unwrap().get(path) {
            return Ok(scope.clone());
        }
        let mut scope = match path.parent() {
            Some(p) => self.scope(p)?,
            None => Arc::new(self.inherited.clone()),
        };
        for (i, root) in self.roots.iter().enumerate() {
            let dir = if path.as_os_str().is_empty() {
                Directory::open(root)?
            } else {
                let slot = Slot {
                    root: root.clone(),
                    name: path.to_owned(),
                };
                match slot.parent(false).and_then(|d| Ok(d.child(slot.leaf())?)) {
                    Ok(d) => d,
                    Err(e)
                        if e.downcast_ref::<io::Error>().is_some_and(|e| {
                            matches!(
                                e.kind(),
                                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                            ) || e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error())
                        }) =>
                    {
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            };
            if let Some(rule) = read_rules(&dir, &root.join(path))? {
                Arc::make_mut(&mut scope).0[i].push(Arc::new(rule));
            }
        }
        Ok(self
            .scopes
            .lock()
            .unwrap()
            .entry(path.to_owned())
            .or_insert(scope)
            .clone())
    }

    // Used for pending edits and copies across differently spelled, matched
    // directories. The regular tree traversal already prunes excluded parents.
    pub fn excludes(&self, path: &Path, is_dir: bool) -> bool {
        let scopes = self.scopes.lock().unwrap();
        let mut scope = &self.inherited;
        let mut current = PathBuf::new();
        for part in path.iter() {
            if let Some(local) = scopes.get(&current) {
                scope = local;
            }
            current.push(part);
            if scope.excludes(&self.roots, &current, current != path || is_dir) {
                return true;
            }
        }
        false
    }
}

fn read_rules(dir: &Directory, base: &Path) -> Result<Option<Gitignore>> {
    let name = Path::new(".gitignore");
    match fs::symlink_metadata(dir.location().join(name)) {
        Ok(meta) if !meta.is_file() => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        _ => {}
    }
    let path = base.join(name);
    let file = dir
        .regular(name.as_os_str())
        .with_context(|| path.display().to_string())?;
    let mut builder = GitignoreBuilder::new(base);
    for (i, line) in BufReader::new(file).lines().enumerate() {
        let line = line.with_context(|| format!("Reading {}", path.display()))?;
        let pattern = if i == 0 {
            line.trim_start_matches('\u{feff}')
        } else {
            &line
        };
        builder
            .add_line(Some(path.clone()), pattern)
            .with_context(|| format!("{}:{}", path.display(), i + 1))?;
    }
    let rules = builder.build()?;
    Ok((!rules.is_empty()).then_some(rules))
}
