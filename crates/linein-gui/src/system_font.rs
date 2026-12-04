use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

enum SystemFont {
    #[cfg(windows)]
    Mapped {
        bytes: memmap2::Mmap,
        _file: fs::File,
    },
    Owned(Vec<u8>),
}

impl SystemFont {
    fn open(path: &Path) -> std::io::Result<Self> {
        #[cfg(windows)]
        if let Ok(mapped) = Self::map_read_only(path) {
            return Ok(mapped);
        }
        fs::read(path).map(Self::Owned)
    }

    /// Retains the file handle to deny writes while the mapping is borrowed.
    /// Windows can still replace the font by renaming the original file.
    #[cfg(windows)]
    fn map_read_only(path: &Path) -> std::io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(path)?;
        let bytes = unsafe { memmap2::MmapOptions::new().map(&file)? };
        Ok(Self::Mapped { bytes, _file: file })
    }

    fn bytes(&self) -> &[u8] {
        match self {
            #[cfg(windows)]
            Self::Mapped { bytes, .. } => bytes,
            Self::Owned(bytes) => bytes,
        }
    }
}

pub fn chinese_font() -> Option<&'static [u8]> {
    static FONT: OnceLock<Option<SystemFont>> = OnceLock::new();
    FONT.get_or_init(|| {
        let directory = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
            .join("Fonts");
        ["msyh.ttc", "msyh.ttf", "simsun.ttc"]
            .iter()
            .find_map(|name| SystemFont::open(&directory.join(name)).ok())
    })
    .as_ref()
    .map(SystemFont::bytes)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn mapping_excludes_writers_and_falls_back_when_one_is_open() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("font.ttc");
        fs::write(&path, b"font bytes")?;

        let mapped = SystemFont::open(&path)?;
        assert!(matches!(mapped, SystemFont::Mapped { .. }));
        assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
        assert_eq!(mapped.bytes(), b"font bytes");
        drop(mapped);

        let _writer = fs::OpenOptions::new().write(true).open(&path)?;
        let copied = SystemFont::open(&path)?;
        assert!(matches!(copied, SystemFont::Owned(_)));
        assert_eq!(copied.bytes(), b"font bytes");
        Ok(())
    }
}
