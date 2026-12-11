use anyhow::{Context, Result};
use std::{env, fs, io::Write, path::PathBuf};

fn path(name: &str) -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .map(|p| p.join("leandiff").join(name))
}

pub(super) fn read(name: &str) -> Option<String> {
    fs::read_to_string(path(name)?).ok()
}

pub(super) fn write(name: &str, value: &str) -> Result<()> {
    let path = path(name).context("No configuration directory")?;
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(value.as_bytes())?;
    tmp.persist(path)?;
    Ok(())
}
