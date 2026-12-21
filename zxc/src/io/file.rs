use std::io::SeekFrom;
use std::path::{Path, PathBuf};

use bytes::BytesMut;
use thiserror::Error;
use tokio::fs::{File, OpenOptions};
use tokio::io::{self, AsyncReadExt, AsyncSeekExt};

use crate::io::write_and_flush;

#[derive(Debug, Error)]
enum FileEvent {
    #[error("write")]
    Write,
    #[error("read")]
    Read,
    #[error("open")]
    Open,
    #[error("seek")]
    Seek,
    #[error("truncate")]
    SetLen,
}

#[derive(Debug, Error)]
#[error("file {event}: {name}: {error}", name = self.name.to_string_lossy())]
pub struct FileErrorInfo {
    name: PathBuf,
    event: FileEvent,
    #[source]
    error: io::Error,
}

impl FileErrorInfo {
    fn new(name: &Path, event: FileEvent, error: io::Error) -> Self {
        Self {
            name: name.to_path_buf(),
            event,
            error,
        }
    }

    pub fn write_fail(name: &Path, error: io::Error) -> Self {
        Self::new(name, FileEvent::Write, error)
    }

    pub fn read_fail(name: &Path, error: io::Error) -> Self {
        Self::new(name, FileEvent::Read, error)
    }

    pub fn open_fail(name: &Path, error: io::Error) -> Self {
        Self::new(name, FileEvent::Open, error)
    }

    pub fn seek_fail(name: &Path, error: io::Error) -> Self {
        Self::new(name, FileEvent::Seek, error)
    }

    fn truncate_fail(name: &Path, error: io::Error) -> Self {
        Self::new(name, FileEvent::SetLen, error)
    }
}

pub async fn create_and_write_file(
    path: &PathBuf,
    contents: &[u8],
) -> Result<File, FileErrorInfo> {
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .truncate(true)
        .write(true)
        .open(path)
        .await
        .map_err(|e| FileErrorInfo::open_fail(path, e))?;
    write_and_flush(&mut file, contents)
        .await
        .map_err(|e| FileErrorInfo::write_fail(path, e))?;
    Ok(file)
}

/// Opens an existing file for reading and writing without creating or
/// truncating it.
pub async fn open_rw(path: &Path) -> Result<File, FileErrorInfo> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .await
        .map_err(|e| FileErrorInfo::open_fail(path, e))
}

// Copy a file and preserve the request metadata xattrs.
//
// Linux: copy user.host, user.http, user.sni, user.is_h2,
// user.authority and user.h2_scheme.
//
// macOS: std::fs::copy already preserves xattrs via
// fclonefileat/fcopyfile, so no explicit copy is needed.
//
// Timestamps and ownership are not copied.
pub async fn copy_with_request_metadata(
    from: impl AsRef<Path>,
    to: impl AsRef<Path>,
) -> io::Result<u64> {
    let from = from.as_ref().to_owned();
    let to = to.as_ref().to_owned();

    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::copy(&from, &to)?;

        #[cfg(target_os = "linux")]
        {
            use crate::core::constants::REQUEST_XATTRS;
            for name in REQUEST_XATTRS {
                if let Ok(Some(value)) = xattr::get(&from, name) {
                    let _ = xattr::set(&to, name, &value);
                }
            }
        }

        Ok(bytes)
    })
    .await
    .map_err(io::Error::other)?
}

pub async fn read_file(
    file: &mut File,
    buf: &mut BytesMut,
) -> Result<(), io::Error> {
    loop {
        match file.read_buf(buf).await {
            Ok(0) => break,
            Ok(_) => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub async fn rewrite_file(
    file: &mut File,
    buf: &[u8],
    path: &Path,
) -> Result<(), FileErrorInfo> {
    file.seek(SeekFrom::Start(0))
        .await
        .map_err(|e| FileErrorInfo::seek_fail(path, e))?;
    file.set_len(0)
        .await
        .map_err(|e| FileErrorInfo::truncate_fail(path, e))?;
    write_and_flush(file, buf)
        .await
        .map_err(|e| FileErrorInfo::write_fail(path, e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::test_support::TestDir;

    fn unique_temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "zxc_copy_request_metadata_{}_{}",
            std::process::id(),
            nanos
        ))
    }

    #[tokio::test]
    async fn test_copy_with_request_metadata()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = unique_temp_dir();
        std::fs::create_dir_all(&dir)?;
        let src = dir.join("src.req");
        let dst = dir.join("dst.req");
        let contents = b"GET / HTTP/1.1\r\nHost: example.com\r\n\r\n";
        std::fs::write(&src, contents)?;

        // macOS preserves xattrs in std::fs::copy. Linux copies the six
        // request xattrs explicitly in copy_with_request_metadata.
        let attrs: [(&str, &[u8]); 6] = [
            ("user.host", b"example.com:443".as_slice()),
            ("user.http", b"1".as_slice()),
            ("user.sni", b"example.com".as_slice()),
            ("user.is_h2", b"1".as_slice()),
            ("user.authority", b"".as_slice()),
            ("user.h2_scheme", b"https".as_slice()),
        ];
        let mut xattr_supported = true;
        for (name, value) in attrs {
            if xattr::set(&src, name, value).is_err() {
                xattr_supported = false;
                break;
            }
        }

        let bytes = copy_with_request_metadata(&src, &dst).await?;
        assert_eq!(bytes, contents.len() as u64);
        assert_eq!(std::fs::read(&dst)?, contents.to_vec());

        if xattr_supported {
            for (name, value) in attrs {
                assert_eq!(xattr::get(&dst, name)?, Some(value.to_vec()));
            }
        }

        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn test_open_rw() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = TestDir::new("file_open_rw");
        let path = fixture.path().join("request.req");
        std::fs::write(&path, "before")?;

        let mut file = open_rw(&path).await?;
        let mut buf = BytesMut::new();
        read_file(&mut file, &mut buf).await?;
        assert_eq!(&buf[..], b"before".as_slice());

        file.seek(SeekFrom::Start(0)).await?;
        write_and_flush(&mut file, b"after!").await?;
        assert_eq!(std::fs::read_to_string(&path)?, "after!");

        let missing = fixture.path().join("missing.req");
        let err = open_rw(&missing)
            .await
            .expect_err("missing file");
        assert!(err.to_string().contains("open"));
        Ok(())
    }
}
