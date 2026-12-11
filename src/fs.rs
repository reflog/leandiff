use anyhow::{Context, Result, ensure};
use rustix::fs::{Mode, OFlags, mkdirat, open, openat};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, File, Permissions},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::PermissionsExt},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// All operations below a comparison root walk one component at a time without
/// following links. /proc/self/fd keeps std and tempfile operations on the same
/// open directory even when another process renames it.
pub struct Directory(File);

impl Directory {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self(
            open(path, DIR, Mode::empty())
                .with_context(|| path.display().to_string())?
                .into(),
        ))
    }

    pub fn child(&self, name: &OsStr) -> io::Result<Self> {
        Ok(Self(openat(&self.0, name, DIR, Mode::empty())?.into()))
    }

    fn mkdir(&self, name: &OsStr, mode: u32) -> io::Result<()> {
        Ok(mkdirat(&self.0, name, Mode::from_bits_truncate(mode))?)
    }

    pub fn location(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }

    pub fn chmod(&self, mode: u32) -> Result<()> {
        Ok(self.0.set_permissions(Permissions::from_mode(mode))?)
    }

    pub fn regular(&self, name: &OsStr) -> Result<File> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let f: File = openat(&self.0, name, flags, Mode::empty())?.into();
        ensure!(
            f.metadata()?.is_file(),
            "Expected a regular file: {}",
            name.display()
        );
        Ok(f)
    }

    pub fn item(&self, name: &OsStr) -> Result<Option<Item>> {
        let path = self.location().join(name);
        let meta = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let mode = meta.permissions().mode() & 0o777;
        let kind = if meta.is_symlink() {
            Kind::Link(fs::read_link(path)?)
        } else if meta.is_dir() {
            Kind::Folder
        } else if meta.is_file() {
            let mut file = self.regular(name)?;
            let mut hash = Sha256::new();
            let size = io::copy(&mut file, &mut hash)?;
            Kind::File {
                size,
                digest: hash.finalize().into(),
            }
        } else {
            Kind::Special
        };
        Ok(Some(Item { mode, kind }))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    File { size: u64, digest: [u8; 32] },
    Folder,
    Link(PathBuf),
    Special,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub mode: u32,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Slot {
    pub root: PathBuf,
    pub name: PathBuf,
}

impl Slot {
    pub fn standalone(path: &Path) -> Result<Self> {
        let path = std::path::absolute(path)?;
        Ok(Self {
            root: path
                .parent()
                .context("Expected a file path")?
                .canonicalize()?,
            name: path.file_name().context("Expected a file name")?.into(),
        })
    }

    pub fn path(&self) -> PathBuf {
        self.root.join(&self.name)
    }

    pub fn leaf(&self) -> &OsStr {
        self.name.file_name().expect("nonempty relative path")
    }

    pub fn parent(&self, create: bool) -> Result<Directory> {
        ensure!(
            self.name
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
                && self.name.file_name().is_some(),
            "Invalid comparison path"
        );
        let mut dir = Directory::open(&self.root)?;
        for component in self.name.parent().unwrap().iter() {
            dir = match dir.child(component) {
                Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                    if let Err(e) = dir.mkdir(component, 0o755)
                        && e.kind() != io::ErrorKind::AlreadyExists
                    {
                        return Err(e.into());
                    }
                    dir.child(component)?
                }
                other => other?,
            }
        }
        Ok(dir)
    }

    pub fn item(&self) -> Result<Option<Item>> {
        match self.parent(false) {
            Ok(dir) => dir.item(self.leaf()),
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    pub fn prepare_directory(&self, expected: Option<&Item>, mode: u32) -> Result<Directory> {
        let dir = self.parent(expected.is_none())?;
        ensure!(
            dir.item(self.leaf())?.as_ref() == expected,
            "Destination changed on disk: {}",
            self.path().display()
        );
        if expected.is_none() {
            dir.mkdir(self.leaf(), 0o700)?;
        }
        let child = dir.child(self.leaf())?;
        if let Some(item) = expected {
            child.chmod(item.mode | (mode & 0o300))?;
        }
        Ok(child)
    }
}

pub fn copy_bytes(mut input: File, output: &mut impl Write) -> Result<Kind> {
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buf = [0; 65536];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        size += n as u64;
    }
    Ok(Kind::File {
        size,
        digest: hash.finalize().into(),
    })
}

/// Stage the exact bytes that were hashed. Publishing a newly created entry
/// must fail if a different writer claimed the destination in the meantime.
pub fn write_file(src: &Slot, dst: &Slot, source: &Item, destination: Option<&Item>) -> Result<()> {
    let input = src.parent(false)?.regular(src.leaf())?;
    let dir = dst.parent(destination.is_none())?;
    let mut temp = NamedTempFile::new_in(dir.location())?;
    ensure!(
        copy_bytes(input, &mut temp)? == source.kind,
        "File snapshot changed"
    );
    temp.as_file()
        .set_permissions(Permissions::from_mode(source.mode))?;
    temp.as_file().sync_all()?;
    ensure!(
        dir.item(dst.leaf())?.as_ref() == destination,
        "Destination changed on disk. Compare again."
    );
    let path = dir.location().join(dst.leaf());
    if destination.is_none() {
        temp.persist_noclobber(path)?;
    } else {
        temp.persist(path)?;
    }
    Ok(())
}

pub fn write_link(dst: &Slot, target: &Path, expected: Option<&Item>) -> Result<()> {
    let dir = dst.parent(expected.is_none())?;
    let staging = tempfile::tempdir_in(dir.location())?;
    let staged = staging.path().join("link");
    std::os::unix::fs::symlink(target, &staged)?;
    ensure!(
        dir.item(dst.leaf())?.as_ref() == expected,
        "Destination changed on disk. Compare again."
    );
    let dest = dir.location().join(dst.leaf());
    if expected.is_none() {
        fs::hard_link(staged, dest)?;
    } else {
        fs::rename(staged, dest)?;
    }
    Ok(())
}
