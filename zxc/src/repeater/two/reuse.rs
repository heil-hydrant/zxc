use bytes::BytesMut;
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

use super::connection::H2Session;
use super::handle::send_h2_reuse;
use crate::proxy::*;
use crate::repeater::prelude::*;

/// A live H2 session that a same-origin redirect hop may reuse.
pub struct ReusableH2 {
    origin: ServerInfoJson,
    session: H2Session<TlsStream<TcpStream>>,
}

impl ReusableH2 {
    pub fn new(
        info: &SendInfo,
        session: H2Session<TlsStream<TcpStream>>,
    ) -> Self {
        Self {
            origin: info.server_info.clone(),
            session,
        }
    }

    /// Returns `true` when `info` targets the same transport.
    pub fn matches(&self, info: &SendInfo) -> bool {
        self.origin == info.server_info
    }

    /// Sends `info` over the live session and returns the response payload
    /// with the session for the next same-origin hop.
    pub async fn send(
        self,
        info: &SendInfo,
    ) -> Result<(Option<BytesMut>, Option<ReusableH2>), ProtocolError> {
        let ReusableH2 {
            origin,
            session,
        } = self;
        let mut h2 = send_h2_reuse(info, session).await?;
        let session = h2
            .take_session()
            .map(|session| ReusableH2 {
                origin,
                session,
            });
        Ok((h2.get_payload(), session))
    }
}
