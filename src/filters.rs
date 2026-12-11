use crate::tree::Status;
use icu_normalizer::ComposingNormalizer;
use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Matching {
    pub ignore_case: bool,
    pub normalize: bool,
}

impl Matching {
    pub fn key(self, name: &OsStr) -> OsString {
        let Some(text) = name.to_str() else {
            return name.to_owned();
        };
        let normalize = |s: &str| ComposingNormalizer::new_nfc().normalize(s).into_owned();
        let mut s = if self.normalize {
            normalize(text)
        } else {
            text.to_owned()
        };
        if self.ignore_case {
            s = unicase::UniCase::unicode(s).to_folded_case();
            if self.normalize {
                s = normalize(&s);
            }
        }
        s.into()
    }
}

#[derive(Clone, Copy)]
pub struct FileFilters {
    pub respect_gitignore: bool,
    pub status: [bool; 3],
    pub names: [bool; 5],
    pub matching: Matching,
}

impl Default for FileFilters {
    fn default() -> Self {
        Self {
            respect_gitignore: true,
            status: [true; 3],
            names: [true, true, true, true, false],
            matching: Matching::default(),
        }
    }
}

impl FileFilters {
    pub fn allows_status(&self, status: Status) -> bool {
        self.status[match status {
            Status::Identical | Status::Folder => 0,
            Status::LeftOnly | Status::RightOnly => 1,
            _ => 2,
        }]
    }

    pub fn allows_path(&self, path: &Path) -> bool {
        path.iter().all(|component| {
            let Some(name) = component.to_str() else {
                return true;
            };
            let lower = name.to_ascii_lowercase();
            let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
            let group = if name.ends_with('~')
                || (name.starts_with('#') && name.ends_with('#'))
                || matches!(
                    ext,
                    "bak" | "backup" | "old" | "orig" | "rej" | "swp" | "swo"
                ) {
                0
            } else if name.starts_with("._")
                || matches!(
                    lower.as_str(),
                    ".ds_store"
                        | "thumbs.db"
                        | "desktop.ini"
                        | ".spotlight-v100"
                        | ".trashes"
                        | "__macosx"
                )
            {
                1
            } else if matches!(
                lower.as_str(),
                ".git"
                    | ".hg"
                    | ".svn"
                    | ".bzr"
                    | "cvs"
                    | "_darcs"
                    | ".gitignore"
                    | ".gitattributes"
                    | ".gitmodules"
                    | ".hgignore"
            ) {
                2
            } else if matches!(
                ext,
                "exe"
                    | "dll"
                    | "o"
                    | "obj"
                    | "so"
                    | "dylib"
                    | "a"
                    | "lib"
                    | "class"
                    | "jar"
                    | "wasm"
                    | "bin"
                    | "pyc"
                    | "zip"
                    | "gz"
                    | "xz"
                    | "7z"
                    | "tar"
                    | "rar"
            ) || lower.contains(".so.")
            {
                3
            } else if matches!(
                ext,
                "png"
                    | "jpg"
                    | "jpeg"
                    | "gif"
                    | "webp"
                    | "svg"
                    | "avif"
                    | "bmp"
                    | "ico"
                    | "tif"
                    | "tiff"
                    | "heic"
                    | "mp3"
                    | "wav"
                    | "flac"
                    | "m4a"
                    | "ogg"
                    | "mp4"
                    | "mov"
                    | "mkv"
                    | "webm"
                    | "avi"
            ) {
                4
            } else {
                return true;
            };
            self.names[group]
        })
    }
}
