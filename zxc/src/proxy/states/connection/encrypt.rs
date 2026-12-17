use std::io;
use std::sync::Arc;

use rustls_pki_types::{ServerName, UnixTime};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::error::SendError;
use tokio::sync::mpsc::{Receiver, Sender};
pub use tokio_rustls::client::TlsStream as ClientTlsStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::client::WebPkiServerVerifier;
use tokio_rustls::rustls::client::danger::ServerCertVerifier;
use tokio_rustls::rustls::server::Acceptor;
pub use tokio_rustls::server::TlsStream as ServerTlsStream;
use tokio_rustls::{LazyConfigAcceptor, StartHandshake, TlsConnector};

use crate::commander::*;
use crate::io::socket::{ConnectError, establish_connection};
use crate::proxy::prelude::*;

const COMPLETE_HANDSHAKE: &str = "Complete Handshake";

impl<T, E> Connection<T, E>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin, // Client Stream
{
    pub async fn perform_handshake(
        self,
    ) -> Result<Connection<StartHandshake<T>, E>, StateError> {
        let handshake =
            LazyConfigAcceptor::new(Acceptor::default(), self.reader)
                .await
                .map_err(StateError::ClientHandshake)?;
        Ok(Connection {
            id: self.id,
            commander: self.commander,
            reader: handshake,
            writer: self.writer,
            buf: self.buf,
            request: self.request,
        })
    }
}

impl<T> Connection<StartHandshake<T>, ClientTlsStream<TcpStream>>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin,
{
    pub async fn complete_handshake(
        self,
        recvr: &mut Receiver<CommanderResponse>,
        server_info: &ServerInfo,
    ) -> Result<
        (Connection<ServerTlsStream<T>, ClientTlsStream<TcpStream>>, Alpn),
        StateError,
    > {
        let cert_chain = self
            .writer
            .get_ref()
            .1
            .peer_certificates()
            .ok_or(StateError::NoPeerCertificate)?;
        let leaf_cert = cert_chain
            .first()
            .ok_or(StateError::NoPeerCertificate)?;

        let server_name = server_info.sni_or_host()?;

        let req = CommanderRequest::GetVerifier(self.id);
        self.commander.send(req).await?;
        let res = recvr
            .recv()
            .await
            .ok_or(CommanderError::RecvContext(COMPLETE_HANDSHAKE))?;
        let verifier = Arc::<WebPkiServerVerifier>::try_from(res)?;

        let verify = verifier
            .verify_server_cert(
                leaf_cert,
                &cert_chain[1..],
                &server_name,
                &[],
                UnixTime::now(),
            )
            .is_ok();

        let digest: CertDigest =
            ring::digest::digest(&ring::digest::SHA256, leaf_cert.as_ref())
                .as_ref()
                .try_into()
                .expect("SHA-256 output is always 32 bytes");

        let alpn = Alpn::from_bytes(self.writer.get_ref().1.alpn_protocol());
        let req = CommanderRequest::CheckServerConfigCache(
            self.id, verify, digest, alpn,
        );
        self.commander.send(req).await?;
        let res = recvr
            .recv()
            .await
            .ok_or(CommanderError::RecvContext(COMPLETE_HANDSHAKE))?;
        let recvd_config = Option::<Arc<ServerConfig>>::try_from(res)?;

        let server_config = match recvd_config {
            Some(config) => config,
            None => {
                let leaf_cert = leaf_cert.clone().into_owned();
                let req = CommanderRequest::GetServerConfig(
                    self.id, verify, digest, leaf_cert, alpn,
                );
                self.commander.send(req).await?;
                let res = recvr
                    .recv()
                    .await
                    .ok_or(CommanderError::RecvContext(COMPLETE_HANDSHAKE))?;
                let result =
                    Result::<Arc<ServerConfig>, CertError>::try_from(res)?;
                result?
            }
        };
        let stream = self
            .reader
            .into_stream(server_config)
            .await
            .map_err(StateError::ClientEncrypt)?;
        Ok((
            Connection {
                id: self.id,
                commander: self.commander,
                reader: stream,
                writer: self.writer,
                buf: self.buf,
                request: self.request,
            },
            alpn,
        ))
    }
}

impl<T> Connection<StartHandshake<T>, TcpStream>
where
    T: AsyncReadExt + AsyncWriteExt + std::marker::Unpin,
{
    pub async fn encrypt_server(
        mut self,
        recvr: &mut Receiver<CommanderResponse>,
        server_info: &mut ServerInfo,
    ) -> Result<
        Connection<StartHandshake<T>, ClientTlsStream<TcpStream>>,
        StateError,
    > {
        let client_hello = self.reader.client_hello();
        let sni = client_hello.server_name();
        let only_h1 = client_hello
            .alpn()
            .map(|mut protos| !protos.any(|p| p == ALPN_H2))
            .unwrap_or(true);
        let alpn = if only_h1 {
            Alpn::Http1
        } else {
            Alpn::None
        };
        let server_name: ServerName = server_info
            .address()
            .parse_sni(sni)?
            .to_owned();
        let stream = server_encrypt(
            SoldierId::Connection(self.id),
            &mut self.commander,
            recvr,
            server_name.clone(),
            self.writer,
            alpn,
        )
        .await?;

        server_info.set_sni(server_name);
        Ok(Connection {
            id: self.id,
            commander: self.commander,
            reader: self.reader,
            writer: stream,
            buf: self.buf,
            request: self.request,
        })
    }
}

#[derive(Debug, Error)]
pub enum ServerEncryptError {
    #[error(transparent)]
    Address(#[from] AddressError),
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error(transparent)]
    Commander(#[from] CommanderError),
    #[error("server encryption: {0}")]
    Io(#[from] io::Error),
}

impl From<SendError<CommanderRequest>> for ServerEncryptError {
    fn from(_: SendError<CommanderRequest>) -> Self {
        Self::Commander(CommanderError::Send)
    }
}

impl From<WrongMessage> for ServerEncryptError {
    fn from(e: WrongMessage) -> Self {
        Self::Commander(CommanderError::WrongMessage(e))
    }
}

pub async fn connect_tls(
    connector: Arc<TlsConnector>,
    server_name: ServerName<'static>,
    stream: TcpStream,
    alpn: Alpn,
) -> Result<TlsStream<TcpStream>, io::Error> {
    match alpn {
        Alpn::Http1 => connector
            .with_alpn(vec![ALPN_H1.to_vec()])
            .connect(server_name, stream),
        Alpn::H2 => connector
            .with_alpn(vec![ALPN_H2.to_vec()])
            .connect(server_name, stream),
        Alpn::None => connector.connect(server_name, stream),
    }
    .await
}

pub async fn server_encrypt(
    id: SoldierId,
    sender: &mut Sender<CommanderRequest>,
    recvr: &mut Receiver<CommanderResponse>,
    server_name: ServerName<'static>,
    stream: TcpStream,
    alpn: Alpn,
) -> Result<TlsStream<TcpStream>, ServerEncryptError> {
    let req = CommanderRequest::GetClientConnector(id);
    sender.send(req).await?;
    let connector = recvr
        .recv()
        .await
        .ok_or(CommanderError::Recv)?
        .try_into()?;
    connect_tls(connector, server_name, stream, alpn)
        .await
        .map_err(Into::into)
}

pub async fn establish_tls(
    id: SoldierId,
    sender: &mut Sender<CommanderRequest>,
    recvr: &mut Receiver<CommanderResponse>,
    server_info: &ServerInfo,
    alpn: Alpn,
) -> Result<TlsStream<TcpStream>, ServerEncryptError> {
    let stream = establish_connection(server_info.address()).await?;
    let sni = server_info.sni_or_host()?;
    server_encrypt(id, sender, recvr, sni, stream, alpn).await
}
