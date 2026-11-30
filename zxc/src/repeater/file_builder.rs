use std::path::PathBuf;

use tracing::trace;

use crate::file_types::{EXT_REQ, EXT_WREQ};
use crate::io::*;

pub const REPEATER_HTTP_FILENAME_REQ: &str = "rep.req";
pub const REPEATER_HTTP_FILENAME_RES: &str = "rep.res";
pub const REPEATER_WS_SCRATCH_FILENAME: &str = "scratch.wreq";

const REPEATER_HTTP_BUILD_INFO: (&str, &str) =
    ("r-", REPEATER_HTTP_FILENAME_REQ);

const REPEATER_WS_BUILD_INFO: (&str, &str) =
    ("r-ws-", REPEATER_WS_SCRATCH_FILENAME);

/// Builds the repeater destination path and copies the source file into it.
pub async fn build_repeater_dest(
    src_file: &PathBuf,
    extension: &str,
) -> Result<PathBuf, DirError> {
    let (prefix, dest_filename) = match extension {
        EXT_REQ => REPEATER_HTTP_BUILD_INFO,
        EXT_WREQ => REPEATER_WS_BUILD_INFO,
        _ => {
            return Err(DirError::UnknownExt(
                src_file.to_string_lossy().to_string(),
            ));
        }
    };

    // The destination root is the session directory, for example
    // `./history/1` for `./history/1/1.req`, or
    // `./history/1/websocket` for `./history/1/websocket/1.wreq`.
    let mut path = session_dir(src_file)
        .ok_or_else(|| DirError::NoTop(src_file.to_string_lossy().to_string()))?;
    if extension == EXT_WREQ {
        path.push("websocket");
    }
    trace!("top| {}", &path.to_string_lossy());

    // Build the destination directory by pushing the prefix and index, for
    // example `./history/1/r-1` or `./history/1/websocket/r-ws-1`.
    let next = incremental(&path, prefix, true)
        .await
        .map_err(DirError::IncrementalDir)?;
    path.push(format!("{}{}", prefix, next));
    trace!("top_dir| {}", &path.to_string_lossy());
    tokio::fs::create_dir(&path)
        .await
        .map_err(DirError::CreateDir)?;

    // Build the destination file by pushing the destination filename, for
    // example `./history/1/r-1/rep.req` or
    // `./history/1/websocket/r-ws-1/scratch.wreq`.
    path.push(dest_filename);
    trace!("dest_file| {}", &path.to_string_lossy());

    // copy src to dest_file with request metadata
    copy_with_request_metadata(src_file, &path)
        .await
        .map_err(DirError::CopyFile)?;

    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use crate::test_support::TestDir;

    use super::*;

    #[tokio::test]
    async fn build_http_dir_test() -> Result<(), Box<dyn Error>> {
        let fixture = TestDir::with_history("file_builder_http")?;
        let root = fixture.path();

        for i in 1..10 {
            let path = root.join(format!("history/{i}/{i}.req"));
            let dest = build_repeater_dest(&path, "req").await?;
            let verify =
                root.join(format!("history/{i}/r-{}/rep.req", i + 1));
            assert_eq!(&verify, &dest);
        }

        Ok(())
    }

    #[tokio::test]
    async fn build_ws_dir_test() -> Result<(), Box<dyn Error>> {
        let fixture = TestDir::with_history("file_builder_ws")?;
        let root = fixture.path();

        for i in 1..10 {
            let path =
                root.join(format!("history/{i}/websocket/{i}.wreq"));
            let dest = build_repeater_dest(&path, "wreq").await?;
            let verify = root.join(format!(
                "history/{i}/websocket/r-ws-{}/scratch.wreq",
                i + 1
            ));
            assert_eq!(&verify, &dest);
        }

        Ok(())
    }
}
