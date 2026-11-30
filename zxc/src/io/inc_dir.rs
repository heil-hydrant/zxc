use std::io::Error;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum DirError {
    #[error("unknown file extension: {0}")]
    UnknownExt(String),
    #[error("top directory not found: {0}")]
    NoTop(String),
    #[error("incremental directory build: {0}")]
    IncrementalDir(#[source] Error),
    #[error("directory create: {0}")]
    CreateDir(#[source] Error),
    #[error("file copy: {0}")]
    CopyFile(#[source] Error),
}

pub async fn incremental<T>(
    directory: T,
    prefix: &str,
    for_dir: bool,
) -> Result<usize, Error>
where
    T: AsRef<Path>,
{
    let mut id = 0;
    let mut dir_list = tokio::fs::read_dir(directory).await?;

    while let Some(entry) = dir_list.next_entry().await? {
        let name = entry.file_name();
        let file_type = entry.file_type().await?;

        let dir_str = if for_dir && file_type.is_dir() {
            name
        } else if !for_dir && file_type.is_file() {
            let path: &Path = name.as_ref();
            let Some(stem) = path.file_stem() else {
                continue;
            };
            stem.into()
        } else {
            continue;
        };
        let high: usize = dir_str
            .to_str()
            .and_then(|s| s.strip_prefix(prefix))
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        if high > id {
            id = high;
        }
    }

    id += 1;
    Ok(id)
}

/// Returns the session directory that contains `path`, for example
/// `./history/1` for `./history/1/r-1/rep.req`.
pub fn session_dir(path: &Path) -> Option<PathBuf> {
    let mut prefix = PathBuf::new();
    let mut components = path.components();

    while let Some(component) = components.next() {
        prefix.push(component.as_os_str());
        if component.as_os_str() == "history" {
            let session = components.next()?;
            prefix.push(session.as_os_str());
            return Some(prefix);
        }
    }

    None
}

#[cfg(test)]
pub mod tests {

    use tokio::fs::{create_dir, write};

    use crate::test_support::TestDir;

    use super::*;

    #[tokio::test]
    async fn test_incremental_dir() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = TestDir::with_history("inc_dir")?;
        let prefix = "r-";
        let mut path = fixture.history();
        for i in 1..11 {
            path.push(i.to_string());
            let next = incremental(&path, prefix, true).await?;
            assert_eq!(next, i + 1);
            path.pop();
        }
        Ok(())
    }

    #[tokio::test]
    async fn test_incremental_file() -> Result<(), Box<dyn std::error::Error>>
    {
        let fixture = TestDir::with_history("inc_dir_file")?;
        let sqlmap_prefix = "q-";
        let ffuf_prefix = "z-";
        let addons = "addons";
        let mut path = fixture.history();
        for i in 1..11 {
            path.push(i.to_string());
            path.push(addons);
            let sql_next = incremental(&path, sqlmap_prefix, false).await?;
            assert_eq!(sql_next, i + 1);
            let ffuf_next = incremental(&path, ffuf_prefix, false).await?;
            assert_eq!(ffuf_next, i + 1);
            path.pop();
            path.pop();
        }
        Ok(())
    }

    #[tokio::test]
    async fn test_incremental_strict_prefix_and_entry_kind()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = TestDir::new("inc_dir_strict");
        let dir = fixture.path();

        create_dir(dir.join("r-2")).await?;
        create_dir(dir.join("x-r-9")).await?;
        write(dir.join("r-5.req"), b"").await?;
        assert_eq!(incremental(dir, "r-", true).await?, 3);

        write(dir.join("q-3.req"), b"").await?;
        write(dir.join("x-q-8.req"), b"").await?;
        create_dir(dir.join("q-9")).await?;
        assert_eq!(incremental(dir, "q-", false).await?, 4);

        Ok(())
    }

    #[test]
    fn test_session_dir() {
        assert_eq!(
            session_dir(Path::new("./history/1/1.req")),
            Some(PathBuf::from("./history/1"))
        );
        assert_eq!(
            session_dir(Path::new("/tmp/zxc/history/1/r-1/rep.req")),
            Some(PathBuf::from("/tmp/zxc/history/1"))
        );
        assert_eq!(session_dir(Path::new("./other/1.req")), None);
    }
}
