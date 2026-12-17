pub mod connection;
pub mod error;

use std::fmt::{Debug, Display};
use std::marker::Unpin;

pub use connection::{Connection, ZStream};
pub use error::*;
use header_plz::OneRequestLine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio_rustls::StartHandshake;
pub use tokio_rustls::client::TlsStream as ClientTlsStream;
pub use tokio_rustls::server::TlsStream as ServerTlsStream;
use tracing::trace;

use crate::CAPACITY_2MB;
use crate::async_step::AsyncStep;
use crate::commander::*;
use crate::io::socket::establish_connection;
use crate::io::write_and_flush;
use crate::proxy::handler_state::handlers::oneoneconn::OneOneConn;
use crate::proxy::handler_state::handlers::{
    handle_http, handle_http2, read_http
};
use crate::proxy::prelude::*;

const PROXY_ESTABLISHED: &[u8; 39] =
    b"HTTP/1.1 200 Connection established\r\n\r\n";

// type alias
pub type Tcp = TcpStream;

pub enum ConnectionState<T> {
    ReadInitialClientData(Connection<T, ZStream>),
    DetermineEncryption(Connection<T, ZStream>),
    DetermineServer(Connection<T, ZStream>, bool),
    EstablishServerConnection(Connection<T, ZStream>, ServerInfo),
    ShouldProxy(Connection<T, Tcp>, ServerInfo),
    Relay(Connection<T, Tcp>, ServerInfo),
    ClientHandShake(
        Connection<T, Tcp>,
        Receiver<CommanderResponse>,
        ServerInfo,
    ),
    EncryptServer(
        Connection<StartHandshake<T>, Tcp>,
        Receiver<CommanderResponse>,
        ServerInfo,
    ),
    CompleteHandshake(
        Connection<StartHandshake<T>, ClientTlsStream<Tcp>>,
        Receiver<CommanderResponse>,
        ServerInfo,
    ),
    HandleTls(
        Connection<ServerTlsStream<T>, ClientTlsStream<Tcp>>,
        Receiver<CommanderResponse>,
        ServerInfo,
        Protocol,
    ),
    HandleTcp(
        Connection<T, Tcp>,
        Receiver<CommanderResponse>,
        ServerInfo,
        Protocol,
    ),
    EstablishTlsTcp(
        Connection<ServerTlsStream<T>, ClientTlsStream<Tcp>>,
        AdditionalHandlerInfo,
    ),
    HandleTlsTcp(Connection<ServerTlsStream<T>, Tcp>, AdditionalHandlerInfo),
    EstablishTcpTls(Connection<T, Tcp>, AdditionalHandlerInfo),
    HandleTcpTls(Connection<T, ClientTlsStream<Tcp>>, AdditionalHandlerInfo),
    End,
}

impl<T> ConnectionState<T>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin,
{
    pub fn new(
        id: usize,
        client: T,
        tx: Sender<CommanderRequest>,
    ) -> ConnectionState<T> {
        Self::ReadInitialClientData(Connection::<T, ZStream>::new(
            id, client, tx,
        ))
    }
}

impl<T> AsyncStep for ConnectionState<T>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin + Sync + Send + 'static + Debug,
{
    type Error = StateError;

    async fn next(self) -> Result<Self, StateError> {
        use ConnectionState::*;
        match self {
            ReadInitialClientData(mut conn) => {
                let request = read_http::<T, OneRequestLine>(
                    &mut conn.reader,
                    &mut conn.buf,
                )
                .await
                .map_err(StateError::InitialRead)?;
                conn.request = Some(request);
                Ok(DetermineEncryption(conn))
            }
            DetermineEncryption(conn) => {
                // Safe to unwrap request as it has been set in previous state
                let tls = conn
                    .request
                    .as_ref()
                    .unwrap()
                    .is_connect_request();
                Ok(DetermineServer(conn, tls))
            }

            DetermineServer(mut conn, tls) => {
                // Safe to unwrap request as it has been set in Read Initial
                // Client Data
                let addr = get_address(
                    conn.request
                        .as_mut()
                        .unwrap()
                        .message_head_mut()
                        .info_line_mut(),
                    tls,
                )?;
                let server_info = ServerInfo::new(addr, tls, None);
                trace!("{}", server_info);
                Ok(EstablishServerConnection(conn, server_info))
            }

            EstablishServerConnection(conn, server_info) => {
                let stream =
                    establish_connection(server_info.address()).await?;
                let conn = Connection::from((conn, stream));
                Ok(ShouldProxy(conn, server_info))
            }

            ShouldProxy(conn, server_info) => {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let request = CommanderRequest::ShouldProxy(
                    conn.id,
                    server_info.address().to_string(),
                    tx,
                );
                conn.commander.send(request).await?;

                match rx.await? {
                    Some(recvr) => {
                        if server_info.is_tls() {
                            Ok(ClientHandShake(conn, recvr, server_info))
                        } else {
                            Ok(HandleTcp(
                                conn,
                                recvr,
                                server_info,
                                Protocol::OneOne,
                            ))
                        }
                    }
                    _ => Ok(Relay(conn, server_info)),
                }
            }

            Relay(mut conn, server_info) => {
                if server_info.is_tls() {
                    write_and_flush(&mut conn.reader, PROXY_ESTABLISHED)
                        .await
                        .map_err(StateError::ClientWrite)
                } else {
                    let request = conn.request.take().unwrap();
                    let mut chained = request.as_chain();
                    conn.writer
                        .write_all_buf(&mut chained)
                        .await
                        .map_err(StateError::ServerWrite)
                }?;
                let _ = tokio::io::copy_bidirectional_with_sizes(
                    &mut conn.reader,
                    &mut conn.writer,
                    CAPACITY_2MB,
                    CAPACITY_2MB,
                )
                .await;
                Ok(End)
            }

            ClientHandShake(mut conn, recvr, server_info) => {
                write_and_flush(&mut conn.reader, PROXY_ESTABLISHED)
                    .await
                    .map_err(StateError::ClientWrite)?;
                let conn = conn.perform_handshake().await?;
                Ok(EncryptServer(conn, recvr, server_info))
            }

            EncryptServer(conn, mut recvr, mut server_info) => {
                let conn = conn
                    .encrypt_server(&mut recvr, &mut server_info)
                    .await?;
                Ok(CompleteHandshake(conn, recvr, server_info))
            }

            CompleteHandshake(conn, mut recvr, server_info) => {
                let (conn, alpn) = conn
                    .complete_handshake(&mut recvr, &server_info)
                    .await?;
                Ok(HandleTls(conn, recvr, server_info, alpn.into()))
            }

            HandleTls(conn, recvr, server_info, protocol) => match protocol {
                Protocol::OneOne => {
                    let mut client = OneOneConn::<_, _, OneRequestLine>::from(
                        (conn, recvr, server_info),
                    );
                    client.msg.take();
                    let client_state = ProxyState::Receive(client);
                    handle_http(client_state).await
                }
                Protocol::Two => {
                    if let Err(e) = handle_http2(conn, server_info).await {
                        tracing::error!("h2 connection error| {e}");
                    }
                    Ok(End)
                }
                Protocol::Websocket => unreachable!(),
            },

            HandleTcp(conn, recvr, server_info, _protocol) => {
                let client = OneOneConn::<_, _, OneRequestLine>::from((
                    conn,
                    recvr,
                    server_info,
                ));
                let client_state = ProxyState::ShouldLog(client);
                handle_http(client_state).await
            }

            EstablishTlsTcp(conn, addinfo) => {
                let tcp = establish_connection(addinfo.address()).await?;
                let conn = Connection::from((conn, tcp));
                Ok(HandleTlsTcp(conn, addinfo))
            }

            HandleTlsTcp(conn, addinfo) => {
                let oneone =
                    OneOneConn::<_, _, OneRequestLine>::from((conn, addinfo));
                let client_state = ProxyState::Send(oneone);
                handle_http(client_state).await
            }

            EstablishTcpTls(mut conn, mut addinfo) => {
                let tls = establish_tls(
                    SoldierId::Connection(conn.id),
                    &mut conn.commander,
                    &mut addinfo.receiver,
                    &addinfo.server_info,
                    Alpn::Http1,
                )
                .await?;
                let conn = Connection::from((conn, tls));
                Ok(HandleTcpTls(conn, addinfo))
            }

            HandleTcpTls(conn, addinfo) => {
                let oneone =
                    OneOneConn::<_, _, OneRequestLine>::from((conn, addinfo));
                let client_state = ProxyState::Send(oneone);
                handle_http(client_state).await
            }
            End => Ok(End),
        }
    }

    fn is_ended(&self) -> bool {
        matches!(self, Self::End)
    }
}

impl<T> Display for ConnectionState<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use ConnectionState::*;
        match self {
            ReadInitialClientData(_) => write!(f, "initial_read"),
            DetermineEncryption(_) => write!(f, "encryption"),
            DetermineServer(..) => write!(f, "server"),
            EstablishServerConnection(..) => write!(f, "server conn"),
            ShouldProxy(..) => write!(f, "should_proxy"),
            Relay(..) => write!(f, "relay"),
            ClientHandShake(..) => write!(f, "client_handshake"),
            EncryptServer(..) => write!(f, "server_encrypt"),
            CompleteHandshake(..) => write!(f, "client_encrypt"),
            HandleTls(_, _, info, _) | HandleTcp(_, _, info, _) => {
                write!(f, "{info}")
            }
            HandleTlsTcp(_, addinfo) | HandleTcpTls(_, addinfo) => {
                write!(f, "{}", addinfo.server_info)
            }
            EstablishTlsTcp(_, addinfo) => {
                write!(f, "establish_tls_tcp| {}", addinfo.server_info)
            }
            EstablishTcpTls(_, addinfo) => {
                write!(f, "establish_tcp_tls| {}", addinfo.server_info)
            }
            End => Ok(()),
        }
    }
}
