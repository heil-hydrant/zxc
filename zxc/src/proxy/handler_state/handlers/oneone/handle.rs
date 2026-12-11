use std::fmt::Debug;

use buffer_plz::Cursor;
use bytes::BytesMut;
use header_plz::body_headers::parse::ParseBodyHeaders;
use header_plz::const_headers::EXPECT;
use header_plz::{OneInfoLine, OneRequestLine, OneResponseLine};
use http_plz::{NormalizerOpts, OneMessageHead, OneOne};
use oneone_plz::state::State;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tracing::{error, trace};

use super::connection::{OneOneConn, OneOneRWError};
use super::error::HandleOneOneError;
use crate::CAPACITY_2MB;
use crate::async_step::async_run;
use crate::commander::*;
use crate::interceptor::*;
use crate::io::file_attr::set_attr;
use crate::io::socket::fill_buffer;
use crate::io::write_and_flush;
use crate::proxy::handler_state::handlers::handle_websocket;
use crate::proxy::prelude::*;
use crate::proxy::states::*;

const CONTINUE_RESPONSE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

// client type alias
type OneOneRequest<T, E> = OneOneConn<T, E, OneRequestLine>;
type ClientState<T, E> = ProxyState<OneOneRequest<T, E>>;

// server type alias
type OneOneResponse<T, E> = OneOneConn<T, E, OneResponseLine>;
type ServerState<T, E> = ProxyState<OneOneResponse<T, E>>;

pub async fn handle_http<T, E, U>(
    mut client_state: ClientState<T, E>,
) -> Result<ConnectionState<U>, StateError>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin + Sync + Send + 'static + Debug,
    E: AsyncReadExt + AsyncWriteExt + Unpin + Sync + Send + 'static + Debug,
    OneOneRequest<T, E>: Reconnect,
    ConnectionState<U>: From<OneOneRequest<T, E>>,
{
    // Try twice to reconnect
    for _ in 0..2 {
        match handle_one_one(client_state).await {
            Ok(proxy_state) => {
                // handle ws
                if let ProxyState::SwitchProtocol(mut conn, _) = proxy_state {
                    let req = CommanderRequest::ShouldProxyWs(conn.id);
                    conn.commander_sendr.send(req).await?;
                    let resp = conn
                        .commander_recvr
                        .recv()
                        .await
                        .ok_or(CommanderError::RecvContext("ShouldProxyWs"))?;
                    let result: bool = resp.try_into()?;
                    if result {
                        trace!("proxy ws| Y");
                        handle_websocket(conn).await?;
                    } else {
                        trace!("proxy ws| N");
                        let _ = tokio::io::copy_bidirectional_with_sizes(
                            &mut conn.reader,
                            &mut conn.writer,
                            CAPACITY_2MB,
                            CAPACITY_2MB,
                        )
                        .await;
                    }
                }
                break;
            }
            Err(e) => {
                client_state = match e {
                    // Sending to the server failed.
                    HandleOneOneError::SendToServer(mut conn, e) => {
                        trace!("send_to_server err| {}", e);
                        conn.reconnect().await?;
                        ProxyState::Send(conn)
                    }
                    HandleOneOneError::ReadFromServer(conn, e) => {
                        trace!("read_from_server err| {}", e);
                        let mut client =
                            OneOneConn::<T, E, OneRequestLine>::from(conn);
                        client.reconnect().await?;
                        trace!("reconnected");
                        ProxyState::ReadModFile(client, ResumeInfo::request())
                    }
                    HandleOneOneError::NeedNewConnection(
                        mut conn,
                        addinfo,
                    ) => {
                        let server_info = ServerInfo::try_from(addinfo)?;
                        let can_reconnect = conn.can_reconnect(&server_info);
                        conn.set_server_info(server_info);
                        if can_reconnect {
                            trace!("reconnect| Y");
                            conn.reconnect().await?;
                            ProxyState::Send(conn)
                        } else {
                            trace!("reconnect| N");
                            let conn_state = ConnectionState::<U>::from(conn);
                            return Ok(conn_state);
                        }
                    }
                    HandleOneOneError::ProxyError(proxy_state_error) => {
                        return Err(StateError::Handler(proxy_state_error));
                    }
                    HandleOneOneError::StatusCode(status_code_error) => {
                        error!("{}", status_code_error);
                        break;
                    }
                    HandleOneOneError::InfoLine(info_line_error) => {
                        error!("{}", info_line_error);
                        break;
                    }
                };
                continue;
            }
        }
    }
    Ok(ConnectionState::End)
}

/// Runs one HTTP/1.1 client/server cycle.
async fn handle_one_one<T, E>(
    mut client_state: ClientState<T, E>,
) -> Result<ServerState<E, T>, HandleOneOneError<T, E>>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin + Send + Sync + 'static,
    E: AsyncReadExt + AsyncWriteExt + Unpin + Send + Sync + 'static,
    OneOneRequest<T, E>: ReadWrite
        + Reconnect
        + Into<OneOneResponse<E, T>>
        + ReadWrite<State = ClientState<T, E>>,
    <OneOneRequest<T, E> as ReadWrite>::Error: Into<ProxyStateError>,
    OneOneResponse<E, T>: ReadWrite<State = ServerState<E, T>>,
    <OneOneResponse<E, T> as ReadWrite>::Error: Into<ProxyStateError>,
{
    client_state = async_run(client_state).await?;
    let mut client_conn = OneOneRequest::<T, E>::try_from(client_state)?;

    match client_conn.path.is_some() {
        // client logged
        true => {
            // set xttr
            let info = ServerInfoJson::from(&client_conn.server_info);
            if let Err(e) = set_attr(client_conn.path(), info).await {
                error!("Set Attr| {}", e);
            }

            let mut server_state = ProxyState::Receive(client_conn.into());
            server_state = async_run(server_state).await?;
            let mut server_conn =
                OneOneResponse::<E, T>::try_from(server_state)?;

            let scode = OneResponseLine::try_build_infoline(
                server_conn.msg_bytes.take().unwrap(), // safe to unwrap
            )?
            .status()?;

            if scode == 101 {
                trace!("ws switch");
                return Ok(ProxyState::SwitchProtocol(
                    server_conn,
                    Protocol::Websocket,
                ));
            }
            trace!("end");
            Ok(ProxyState::End(server_conn))
        }
        // if client not logged, Relay
        false => {
            trace!("relay");
            let mut reader = BufReader::new(&mut client_conn.writer);
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                tokio::io::copy_buf(&mut reader, &mut client_conn.reader),
            )
            .await;
            Ok(ProxyState::End(client_conn.into()))
        }
    }
}

pub async fn read_http<T, U>(
    reader: &mut T,
    buf: &mut BytesMut,
) -> Result<OneOne<U>, OneOneRWError>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin,
    U: OneInfoLine + std::fmt::Debug,
    OneMessageHead<U>: ParseBodyHeaders,
    OneOneRWError: From<oneone_plz::error::Error<U>>,
{
    let mut frame_state = State::<U>::new();
    let mut cbuf = Cursor::new(buf);
    loop {
        // `WaitingForContinue` means the request head is complete but
        // oneone-plz is holding the body until the client sees a 100.
        // Answer before the next read; otherwise both sides wait.
        if frame_state.is_waiting_for_continue() {
            trace!("100 Continue");
            write_and_flush(reader, CONTINUE_RESPONSE)
                .await
                .map_err(OneOneRWError::Write)?;
        }

        let event = fill_buffer(reader, &mut cbuf)
            .await
            .map_err(OneOneRWError::Read)?;
        frame_state = frame_state.try_next(event)?;

        if frame_state.is_ended() {
            let mut frame = frame_state.try_into_frame()?;
            // zxc now owns the expectation. The origin must not repeat the
            // handshake, or it can emit a 100 that precedes the real response.
            if frame.is_request() {
                frame
                    .header_map_mut()
                    .remove_value_token_on_key_all(EXPECT, b"100-continue");
            }
            frame.try_decompress(buf)?;
            NormalizerOpts::builder()
                .build()
                .normalize(&mut frame);
            return Ok(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::duplex;

    use super::*;

    #[tokio::test]
    async fn read_http_sends_continue_and_strips_expect() {
        let (mut client, mut peer) = duplex(1024);
        let request = b"POST /upload HTTP/1.1\r\n\
                        Host: example.com\r\n\
                        Expect: 100-continue\r\n\
                        Content-Length: 5\r\n\r\n";
        let forwarded = b"POST /upload HTTP/1.1\r\n\
                          Host: example.com\r\n\
                          Content-Length: 5\r\n\
                          connection: close\r\n\r\n\
                          hello";

        let peer_task = tokio::spawn(async move {
            peer.write_all(request).await.unwrap();
            peer.flush().await.unwrap();

            let mut interim = [0u8; CONTINUE_RESPONSE.len()];
            peer.read_exact(&mut interim)
                .await
                .unwrap();
            assert_eq!(interim.as_slice(), CONTINUE_RESPONSE);

            peer.write_all(b"hello").await.unwrap();
            peer.flush().await.unwrap();
        });

        let mut buf = BytesMut::new();
        let frame = read_http::<_, OneRequestLine>(&mut client, &mut buf)
            .await
            .unwrap();
        peer_task.await.unwrap();

        assert_eq!(&frame.into_bytes()[..], &forwarded[..]);
    }

    #[tokio::test]
    async fn read_http_decompresses_body() {
        use body_plz::variants::Body;

        // gzip("hello")
        const GZIP_HELLO: &[u8] = &[
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xcb,
            0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00, 0x86, 0xa6, 0x10, 0x36, 0x05,
            0x00, 0x00, 0x00,
        ];
        let mut request = b"POST /upload HTTP/1.1\r\n\
                            Host: example.com\r\n\
                            Content-Encoding: gzip\r\n\
                            Content-Length: "
            .to_vec();
        request.extend_from_slice(GZIP_HELLO.len().to_string().as_bytes());
        request.extend_from_slice(b"\r\n\r\n");
        request.extend_from_slice(GZIP_HELLO);

        let (mut client, mut peer) = duplex(1024);
        let peer_task = tokio::spawn(async move {
            peer.write_all(&request).await.unwrap();
            peer.flush().await.unwrap();
        });

        let mut buf = BytesMut::new();
        let frame = read_http::<_, OneRequestLine>(&mut client, &mut buf)
            .await
            .unwrap();
        peer_task.await.unwrap();

        match frame.body() {
            Some(Body::Raw(body)) => assert_eq!(body.as_ref(), b"hello"),
            other => panic!("expected raw decompressed body, got {other:?}"),
        }
        let bytes = frame.into_bytes();
        assert!(
            !bytes
                .windows(b"content-encoding".len())
                .any(|w| w.eq_ignore_ascii_case(b"content-encoding")),
            "content-encoding should be removed after decompression"
        );
        assert!(bytes.ends_with(b"\r\n\r\nhello"));
    }
}
