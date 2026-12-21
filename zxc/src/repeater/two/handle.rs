use bytes::BytesMut;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

use super::connection::{H2Session, Rh2};
use super::reuse::ReusableH2;
use crate::async_step::async_run;
use crate::io::*;
use crate::proxy::*;
use crate::repeater::prelude::*;

/// Rejects H2 replay requests that target a non-TLS upstream.
pub fn ensure_h2_tls(info: &SendInfo) -> Result<(), RepeaterError> {
    if info.is_h2 == Some(true) && !info.server_info.is_tls() {
        return Err(RepeaterError::H2RequiresTls);
    }
    Ok(())
}

/// Sends one exchange on a fresh H2 connection.
///
/// Returns the response payload and the live session for same-origin reuse.
pub async fn send_h2(
    conn: RepeaterConn<TlsStream<TcpStream>>,
    info: &SendInfo,
) -> Result<(Option<BytesMut>, Option<ReusableH2>), ProtocolError> {
    let file = open_rw(&conn.path).await?;
    let mut h2_conn = Rh2::from((conn, file));
    h2_conn = run(h2_conn).await?;
    let session = h2_conn
        .take_session()
        .map(|session| ReusableH2::new(info, session));
    Ok((h2_conn.get_payload(), session))
}

/// Runs one exchange over an already established H2 session.
pub async fn send_h2_reuse<T>(
    info: &SendInfo,
    session: H2Session<T>,
) -> Result<Rh2<T>, ProtocolError>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin,
{
    let file = open_rw(&info.file).await?;
    let h2_conn = Rh2::with_session(
        info.file.clone(),
        file,
        info.update.unwrap_or(true),
        info.h2_info.clone(),
        session,
    );
    run(h2_conn).await
}

async fn run<T>(h2: Rh2<T>) -> Result<Rh2<T>, ProtocolError>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin,
{
    let state = RepeaterState::ReadFromFile(h2);
    match async_run(state).await? {
        RepeaterState::End(hconn) => Ok(hconn),
        _ => {
            unreachable!();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use bytes::BytesMut;
    use http_plz::Response;
    use tokio::io::duplex;
    use two_plz::client::ClientBuilder;
    use two_plz::server::ServerBuilder;

    use super::*;
    use crate::forward_info::H2Info;
    use crate::proxy::ServerInfoJson;
    use crate::repeater::file_builder::{
        REPEATER_HTTP_FILENAME_REQ, REPEATER_HTTP_FILENAME_RES
    };
    use crate::test_support::TestDir;

    fn send_info(file: PathBuf) -> SendInfo {
        SendInfo {
            file,
            update: Some(false),
            server_info: ServerInfoJson {
                host: "example.com:443".to_string(),
                http: None,
                sni: Some("example.com".to_string()),
            },
            is_h2: Some(true),
            h2_info: Some(H2Info::new(
                Some("example.com".to_string()),
                Some("https".to_string()),
            )),
            follow: FollowMode::Never,
        }
    }

    #[tokio::test]
    async fn test_h2_session_reuses_connection_for_next_exchange() {
        let fixture = TestDir::new("h2_reuse");
        let hop1 = fixture.path().join("hops/1");
        let hop2 = fixture.path().join("hops/2");
        std::fs::create_dir_all(&hop1).unwrap();
        std::fs::create_dir_all(&hop2).unwrap();
        let file1 = hop1.join(REPEATER_HTTP_FILENAME_REQ);
        let file2 = hop2.join(REPEATER_HTTP_FILENAME_REQ);
        std::fs::write(
            &file1,
            "GET /one HTTP/1.1\r\nHost: example.com\r\n\r\n",
        )
        .unwrap();
        std::fs::write(
            &file2,
            "GET /two HTTP/1.1\r\nHost: example.com\r\n\r\n",
        )
        .unwrap();

        let (client_io, server_io) = duplex(64 * 1024);
        let (paths_tx, paths_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let mut conn = ServerBuilder::new()
                .handshake(server_io)
                .await
                .unwrap();
            let mut paths = Vec::new();
            while paths.len() < 2 {
                let (request, mut responder) =
                    conn.accept().await.unwrap().unwrap();
                paths.push(request.path().to_string());
                let response = Response::builder()
                    .status(200)
                    .body(BytesMut::from("ok"))
                    .build()
                    .unwrap();
                responder
                    .send_response(response)
                    .unwrap();
            }
            let _ = paths_tx.send(paths);
            // Keep polling the connection so the queued final response is
            // written while the client still holds the session open.
            while let Some(result) = conn.accept().await {
                result.unwrap();
            }
        });

        let (client_conn, send_request) = ClientBuilder::new()
            .handshake(client_io)
            .await
            .unwrap();
        let session = H2Session::new(client_conn, send_request);

        let mut first = send_h2_reuse(&send_info(file1.clone()), session)
            .await
            .unwrap();
        let payload = first.get_payload().unwrap();
        assert!(payload.starts_with(b"HTTP/2 200"));
        assert!(payload.ends_with(b"ok"));
        let session = first.take_session().unwrap();
        assert_eq!(
            std::fs::read(hop1.join(REPEATER_HTTP_FILENAME_RES)).unwrap(),
            &payload[..]
        );

        let mut second = send_h2_reuse(&send_info(file2), session)
            .await
            .unwrap();
        let payload = second.get_payload().unwrap();
        assert!(payload.ends_with(b"ok"));
        assert!(second.take_session().is_some());
        assert_eq!(
            std::fs::read(hop2.join(REPEATER_HTTP_FILENAME_RES)).unwrap(),
            &payload[..]
        );

        assert_eq!(paths_rx.await.unwrap(), vec!["/one", "/two"]);
        server.abort();
    }
}
