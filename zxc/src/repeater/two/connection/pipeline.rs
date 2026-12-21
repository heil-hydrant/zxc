use std::path::{Path, PathBuf};

use bytes::BytesMut;
use futures_util::FutureExt;
use http_plz::{OneRequest, Request};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::trace;
use two_plz::client::ClientBuilder;

use super::Rh2;
use crate::forward_info::H2Info;
use crate::proxy::handler_state::handlers::decompress;
use crate::proxy::handler_state::transition::UpdateLogExt;
use crate::proxy::*;
use crate::repeater::prelude::*;

/// Builds an H2 request from the raw `rep.req` bytes.
///
/// # Note
///
/// Normalization is only requested from `parse_bytes`, which is reached when
/// `b:update` is true. The write fallback reparses the payload without
/// normalizing, so `b:update == false` sends the user bytes unchanged.
fn build_h2_request(
    buf: BytesMut,
    h2_info: Option<&H2Info>,
    normalize: bool,
) -> Result<Request, UpdateMsgError> {
    let mut one = OneRequest::try_from(buf)?;
    if normalize {
        http_plz::NormalizerOpts::builder()
            .build()
            .normalize(&mut one);
    }
    let mut request = Request::try_from(one)?;
    if let Some(h2_info) = h2_info {
        h2_info.apply_to_request(&mut request)?;
    }
    Ok(request)
}

// Based on b:update variable set by user in UI
impl<T> ShouldUpdate for Rh2<T> {
    #[inline(always)]
    fn should_update(&self) -> bool {
        self.update
    }
}

impl<T> AddRaw for Rh2<T> {
    fn add_raw(&mut self, buf: BytesMut) -> Result<(), UpdateMsgError> {
        self.pending_request =
            Some(build_h2_request(buf, self.h2_info.as_ref(), false)?);
        Ok(())
    }
}

impl<T> BytesToMsg for Rh2<T> {
    fn parse_bytes(&mut self, buf: BytesMut) -> Result<(), UpdateMsgError> {
        let frame = build_h2_request(buf, self.h2_info.as_ref(), true)?;
        let payload = frame
            .clone()
            .into_one_rep()
            .into_bytes();
        self.payload = Some(payload);
        self.pending_request = Some(frame);
        Ok(())
    }
}

impl<T> Rewrite for Rh2<T> {
    fn file_data_and_path(&mut self) -> (&mut File, &[u8], &Path) {
        // safe to unwrap,
        // since data is set in read_from_file / update frame state
        (&mut self.file, self.payload.as_ref().unwrap(), self.path.as_path())
    }
}

impl<T> Persist for Rh2<T> {
    // If frame was uploaded, then rewrite
    #[inline]
    fn should_rewrite(&self) -> bool {
        self.update
    }
}

impl<T> Log for Rh2<T> {
    fn path(&self) -> &PathBuf {
        &self.path
    }

    fn log_data(&self) -> &[u8] {
        // safe to unwrap,
        // since data is set in read_from_file / update frame state
        self.payload.as_ref().unwrap()
    }
}

impl<T> ReadWrite for Rh2<T>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin,
{
    type Error = ProtocolError;
    type State = RepeaterState<Self>;

    async fn read(mut self) -> Result<RepeaterState<Self>, Self::Error> {
        let client_conn = self
            .client_conn
            .as_mut()
            .ok_or(Http2Error::MissingClientConnection)?;
        let mut response_future = self
            .response_future
            .take()
            .ok_or(Http2Error::MissingResponseFuture)?;

        // No tokio::spawn: keep driving the connection while waiting for the
        // single response so flow control and SETTINGS are still processed.
        // Prefer a ready response so a connection closing right after the
        // response does not discard it.
        let response = tokio::select! {
            biased;
            response = &mut response_future => response,
            result =  client_conn => {
                // The connection driver may have read the response frames and
                // then observed EOF in the same poll. Prefer a ready response
                // over the connection result.
                match (&mut response_future).now_or_never() {
                    Some(response) => response,
                    None => {
                        result?;
                        return Err(Http2Error::Closed.into());
                    }
                }
            }
        };
        let mut response =
            response.map_err(|e| Http2Error::from(e.into_parts().1))?;

        decompress(&mut response, &mut self.buf)?;

        self.payload = Some(response.into_one_rep().into_bytes());
        trace!("read");
        Ok(RepeaterState::WriteResponse(self))
    }

    async fn write(mut self) -> Result<RepeaterState<Self>, Self::Error> {
        let request = self
            .pending_request
            .take()
            .ok_or(Http2Error::MissingRequest)?;
        let reused = self.client_conn.is_some() && self.send_request.is_some();
        let (client_conn, mut send_request) =
            match (self.client_conn.take(), self.send_request.take()) {
                (Some(client_conn), Some(send_request)) => {
                    (client_conn, send_request)
                }
                _ => {
                    let stream = self
                        .stream
                        .take()
                        .ok_or(Http2Error::MissingStream)?;
                    ClientBuilder::new()
                        .handshake(stream)
                        .await?
                }
            };
        let response_future = match send_request.send_request(request) {
            Ok(response_future) => response_future,
            // The reused connection is unusable (GOAWAY, reset, or closed);
            // let the caller retry on a fresh connection.
            Err(e) if reused => return Err(Http2Error::ReuseSend(e).into()),
            Err(e) => return Err(e.into()),
        };
        self.client_conn = Some(client_conn);
        self.send_request = Some(send_request);
        self.response_future = Some(response_future);
        trace!("write");
        Ok(RepeaterState::Receive(self))
    }
}

impl<T> UpdateLogExt for Rh2<T> {
    // rep.res
    fn update_extension(&mut self) {
        self.path
            .set_file_name(REPEATER_HTTP_FILENAME_RES);
    }
}

impl<T> WriteResponse for Rh2<T> {}

#[cfg(test)]
mod tests {
    use header_plz::const_headers::CONTENT_LENGTH;

    use super::*;

    const REQUEST: &str = "POST /submit HTTP/1.1\r\n\
                           Host: example.com\r\n\
                           Content-Length: 1\r\n\r\n\
                           hello";

    #[test]
    fn test_build_h2_request_without_normalize_keeps_raw_headers() {
        let req =
            build_h2_request(BytesMut::from(REQUEST), None, false).unwrap();

        assert_eq!(req.authority(), None);
        assert_eq!(req.scheme(), None);
        assert_eq!(
            req.headers()
                .value_of_key(CONTENT_LENGTH),
            Some(&b"1"[..])
        );
    }

    #[test]
    fn test_build_h2_request_applies_only_provided_pseudo_headers() {
        let raw = "GET https://original.test/path HTTP/1.1\r\n\
                   Host: original.test\r\n\r\n";
        let h2_info = H2Info::new(Some("changed.test:443".to_string()), None);

        let req = build_h2_request(BytesMut::from(raw), Some(&h2_info), false)
            .unwrap();

        assert_eq!(req.authority(), Some("changed.test:443"));
        assert_eq!(req.scheme().map(|s| s.as_str()), Some("https"));
    }

    #[test]
    fn test_build_h2_request_preserves_explicit_empty_scheme() {
        let h2_info = H2Info::new(None, Some(String::new()));

        let req =
            build_h2_request(BytesMut::from(REQUEST), Some(&h2_info), false)
                .unwrap();

        assert_eq!(req.scheme().map(|s| s.as_str()), Some(""));
    }
}
