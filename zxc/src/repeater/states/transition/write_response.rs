use tracing::trace;

use crate::io::*;
use crate::proxy::handler_state::transition::UpdateLogExt;
use crate::proxy::Log;

/// Logs the response to a file.
///
/// `UpdateLogExt` selects the response path and `Log` supplies that path.
/// HTTP connections reuse `Log::log_data` as the response body; WebSocket
/// connections override `response_data`, because `log_data` still holds the
/// frame that was sent.
pub trait WriteResponse: UpdateLogExt + Log {
    fn response_data(&self) -> &[u8] {
        self.log_data()
    }
}

/// Logs the response to disk.
pub async fn log_response<T>(mut conn: T) -> Result<T, FileErrorInfo>
where
    T: WriteResponse,
{
    conn.update_extension();
    let path = conn.path();
    trace!("{:?}", path);
    let response_data = conn.response_data();
    if !response_data.is_empty() {
        create_and_write_file(path, response_data).await?;
    }
    Ok(conn)
}
