use header_plz::{RequestLine, ResponseLine};
use http_plz::Request;
use rustc_hash::FxHashMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::select;
use tokio::sync::mpsc::Sender;
use tokio::sync::oneshot;
use tokio::task::{Id, JoinSet};
use tracing::{Instrument, error, trace};
use two_plz::client::{ClientBuilder, SendRequest};
use two_plz::error::Reason;
use two_plz::server::{SendResponse, ServerBuilder};

use super::connection::TwoConn;
use super::decompress;
use super::error::Http2Error;
use super::upstream::connect_h2;
use crate::async_step::async_run;
use crate::commander::*;
use crate::io::file_attr::set_h2_attr;
use crate::proxy::prelude::*;

pub async fn handle_http2<T, E>(
    conn: Connection<T, E>,
    server_info: ServerInfo,
) -> Result<(), Http2Error>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin,
    E: AsyncReadExt + AsyncWriteExt + Unpin + Send + 'static,
{
    let mut h2_tasks = JoinSet::new();
    let mut stream_soldiers: FxHashMap<Id, SoldierId> = FxHashMap::default();
    let mut server_conn = ServerBuilder::new()
        .handshake(conn.reader)
        .await?;

    let (client_conn, client) = ClientBuilder::new()
        .handshake(conn.writer)
        .await?;

    let driver = h2_tasks.spawn(async move {
        if let Err(e) = client_conn.await {
            error!("h2 upstream connection driver error| {e}");
        }
    });
    let driver_id = driver.id();

    let conn_id = conn.id;
    let commander_tx = conn.commander.clone();

    loop {
        select! {
            result = server_conn.accept() => {
                let Some(result) = result else {
                    break;
                };
                let (request, send_response) = match result {
                    Ok(pair) => pair,
                    Err(e) => {
                        error!("h2 accept error| {e}");
                        continue;
                    }
                };

                let stream_id: u32 = send_response.stream_id().into();
                let soldier_id = SoldierId::H2Stream {
                    conn_id,
                    stream_id,
                };
                let send_request = client.clone();
                let commander_tx = commander_tx.clone();
                let server_info = server_info.clone();
                let stream_span = tracing::span!(
                    tracing::Level::TRACE,
                    "H2Stream",
                    conn = conn_id,
                    stream = stream_id
                );

                let task = h2_tasks.spawn(
                    async move {
                        let res = handle_stream(
                            soldier_id,
                            request,
                            send_response,
                            send_request,
                            commander_tx.clone(),
                            server_info,
                        )
                        .await;

                        let _ = commander_tx
                            .send(CommanderRequest::Close(soldier_id))
                            .await;

                        if let Err(e) = res {
                            error!("h2 stream error| {e}");
                        }
                    }
                    .instrument(stream_span),
                );
                stream_soldiers.insert(task.id(), soldier_id);
            }
            res = h2_tasks.join_next_with_id(), if !h2_tasks.is_empty() => {
                match res {
                    Some(Ok((id, _))) if id == driver_id => {
                        trace!("h2 upstream driver finished");
                        break;
                    }
                    Some(Err(e)) if e.id() == driver_id => {
                        if !e.is_cancelled() {
                            error!("h2 upstream driver task| {e}");
                        }
                        break;
                    }
                    Some(Ok((id, _))) => {
                        stream_soldiers.remove(&id);
                    }
                    Some(Err(e)) => {
                        if let Some(soldier_id) = stream_soldiers.remove(&e.id()) {
                            let _ = commander_tx
                                .send(CommanderRequest::Close(soldier_id))
                                .await;
                        }
                        if !e.is_cancelled() {
                            error!("h2 task panicked| {e}");
                        }
                    }
                    None => {}
                }
            }
        }
    }

    h2_tasks.abort_all();
    while let Some(res) = h2_tasks.join_next().await {
        if let Err(e) = res
            && !e.is_cancelled()
        {
            error!("h2 task shutdown| {e}");
        }
    }

    for (_, soldier_id) in stream_soldiers.drain() {
        let _ = commander_tx
            .send(CommanderRequest::Close(soldier_id))
            .await;
    }

    Ok(())
}

async fn handle_stream(
    soldier_id: SoldierId,
    request: Request,
    send_response: SendResponse,
    send_request: SendRequest,
    commander_tx: Sender<CommanderRequest>,
    server_info: ServerInfo,
) -> Result<(), Http2Error> {
    trace!("h2 stream start | {soldier_id}");
    let (tx, rx) = oneshot::channel();
    commander_tx
        .send(CommanderRequest::H2StreamRegister(soldier_id, tx))
        .await?;
    let commander_rx = rx.await?;

    let mut h2req = TwoConn::<RequestLine>::new(
        soldier_id,
        request,
        send_response,
        send_request,
        commander_tx.clone(),
        commander_rx,
        server_info,
    );
    let msg = h2req
        .msg
        .as_mut()
        .ok_or(Http2Error::MissingRequest)?;
    decompress(msg, &mut h2req.buf)?;

    let client_state = ProxyState::ShouldLog(h2req);
    let client_state = async_run(client_state).await?;
    let server_state = match client_state {
        ProxyState::End(client_conn) => {
            set_attr(&client_conn).await;
            let server_conn = TwoConn::<ResponseLine>::from(client_conn);
            ProxyState::Receive(server_conn)
        }
        ProxyState::NewConnection(conn, info) => {
            handle_new_connection(conn, info).await?
        }
        _ => return Err(Http2Error::UnexpectedState),
    };
    let _ = async_run(server_state).await?;

    Ok(())
}

async fn handle_new_connection(
    mut conn: TwoConn<RequestLine>,
    info: ServerInfoJson,
) -> Result<ProxyState<TwoConn<ResponseLine>>, Http2Error> {
    let new_info = match ServerInfo::try_from(info) {
        Ok(info) => info,
        Err(e) => {
            conn.send_response
                .send_reset(Reason::REFUSED_STREAM);
            return Err(e.into());
        }
    };

    let upstream = match connect_h2(&mut conn, &new_info).await {
        Ok(upstream) => upstream,
        Err(e) => {
            conn.send_response
                .send_reset(Reason::REFUSED_STREAM);
            return Err(e);
        }
    };
    conn.server_info = new_info;
    let (mut driver, sender) = upstream;
    conn.send_request = sender;
    let client_conn = match conn.write().await? {
        ProxyState::End(conn) => conn,
        _ => return Err(Http2Error::UnexpectedState),
    };

    set_attr(&client_conn).await;
    let server_conn = TwoConn::<ResponseLine>::from(client_conn);
    let read_fut = server_conn.read();
    tokio::pin!(read_fut);
    let state = tokio::select! {
        state = &mut read_fut => state?,
        result = &mut driver => {
            result?;
            return Err(Http2Error::Closed);
        }
    };
    Ok(state)
}

async fn set_attr(req: &TwoConn<RequestLine>) {
    if let Some(path) = req.path.as_ref() {
        let info = ServerInfoJson::from(&req.server_info);
        if let Err(e) = set_h2_attr(path, info, req.h2_pseudo.as_ref()).await {
            error!("h2 set attr| {e}");
        }
    }
}
