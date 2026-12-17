use header_plz::RequestLine;
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use two_plz::client::{ClientBuilder, ClientConnection, SendRequest};

use super::connection::TwoConn;
use super::error::Http2Error;
use crate::commander::{ALPN_H2, Alpn};
use crate::proxy::prelude::*;

pub(crate) async fn connect_h2(
    conn: &mut TwoConn<RequestLine>,
    server_info: &ServerInfo,
) -> Result<(ClientConnection<TlsStream<TcpStream>>, SendRequest), Http2Error>
{
    if !server_info.is_tls() {
        return Err(Http2Error::H2RequiresTls);
    }

    let stream = establish_tls(
        conn.id,
        &mut conn.commander_sendr,
        &mut conn.commander_recvr,
        server_info,
        Alpn::H2,
    )
    .await?;

    let negotiated = stream.get_ref().1.alpn_protocol();
    if negotiated != Some(ALPN_H2) {
        return Err(Http2Error::UnexpectedAlpn {
            expected: "h2",
            negotiated: negotiated
                .map(|alpn| String::from_utf8_lossy(alpn).into_owned()),
        });
    }

    let (driver, sender) = ClientBuilder::new()
        .handshake(stream)
        .await?;

    Ok((driver, sender))
}
