mod impl_boundary;

use std::fmt::Debug;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::BytesMut;
use serde_json::{Value, json};
use tokio::net::UnixStream;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::trace;
use zxc_derive::{Buffer, CloseAction, FlushStorage, NotifyCommander};

use crate::CAPACITY_2MB;
use crate::async_step::AsyncStep;
use crate::commander::codec::perform_codec_op;
use crate::forward_info::ForwardInfo;
use crate::io::*;
use crate::proxy::*;
use crate::repeater::prelude::*;
use crate::repeater::redirect::{self, RedirectError};
use crate::run::boundary::*;

const SEND_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_HOPS: usize = 10;

/// Tells the UI which request file to open and where it is sent.
fn describe(info: &SendInfo, reply: &mut Value) {
    reply["file"] = json!(info.file);
    reply["server_info"] = json!(info.server_info);
    reply["is_h2"] = json!(info.is_h2 == Some(true));
    if let Some(h2_info) = &info.h2_info {
        reply["h2_info"] = json!(h2_info);
    }
}

// Handler for Repeater side of the PROXY
#[derive(Buffer, FlushStorage, CloseAction, NotifyCommander)]
pub struct RepeaterHandler {
    buf: BytesMut,
    tls_connector: Arc<TlsConnector>,
    ws_handles: Vec<RepeaterWsHandle>,
    ws_index: usize,
    ws_tracker: TaskTracker,
    ws_token: CancellationToken,
    from_commander: Receiver<ForwardInfo>,
    to_commander: Sender<ForwardInfo>,
}

impl RepeaterHandler {
    #[inline(always)]
    pub fn new(
        tls_connector: Arc<TlsConnector>,
        from_commander: Receiver<ForwardInfo>,
        to_commander: Sender<ForwardInfo>,
    ) -> RepeaterHandler {
        RepeaterHandler {
            buf: BytesMut::with_capacity(CAPACITY_2MB),
            tls_connector,
            ws_handles: vec![],
            ws_index: 1,
            ws_tracker: TaskTracker::new(),
            ws_token: CancellationToken::new(),
            from_commander,
            to_commander,
        }
    }

    /// Sends `info` within `deadline`, returning the response size and the
    /// H2 session the next same-origin hop may reuse.
    async fn send_within(
        &self,
        info: &SendInfo,
        deadline: Instant,
        reuse: Option<ReusableH2>,
    ) -> Result<(usize, Option<ReusableH2>), RepeaterError> {
        let (data, session) = tokio::time::timeout_at(
            deadline.into(),
            self.send_request(info, reuse),
        )
        .await
        .map_err(|_| RepeaterError::SendTimeout)??;
        Ok((data.map_or(0, |d| d.len()), session))
    }

    async fn send_request(
        &self,
        info: &SendInfo,
        reuse: Option<ReusableH2>,
    ) -> Result<(Option<BytesMut>, Option<ReusableH2>), RepeaterError> {
        ensure_h2_tls(info)?;
        if info.is_h2 == Some(true)
            && let Some(reuse) = reuse.filter(|reuse| reuse.matches(info))
        {
            match reuse.send(info).await {
                Ok(result) => return Ok(result),
                // The peer closed or reset the reused connection before
                // the request was queued; retry on a fresh connection.
                Err(ProtocolError::H2(Http2Error::ReuseSend(_))) => {}
                Err(e) => return Err(e.into()),
            }
        }

        match self
            .establish_conn(info.clone())
            .await?
        {
            RepeaterConnState::HandleTcp(conn) => {
                Ok((handle_http(conn).await?.get_payload(), None))
            }
            RepeaterConnState::HandleTls(conn) => {
                Ok((handle_http(conn).await?.get_payload(), None))
            }
            RepeaterConnState::HandleH2(conn) => {
                Ok(send_h2(conn, info).await?)
            }
            _ => unreachable!(),
        }
    }

    /// Follows redirects after a send until the response is final.
    /// The mode forbids the target, or a limit is reached.
    /// Each hop is saved under `hops/<n>`; a failed send still describes the
    /// request it tried.
    async fn follow_chain(
        &self,
        mut info: SendInfo,
        deadline: Instant,
        reply: &mut Value,
        mut session: Option<ReusableH2>,
    ) {
        for hop in 1..=MAX_HOPS + 1 {
            let policy = redirect::Policy::Auto(info.follow);
            let next = match redirect::prepare_hop(&info, &policy).await {
                Ok(_) if hop > MAX_HOPS => {
                    reply["stopped"] = json!("redirect limit reached");
                    return;
                }
                Ok(next) => next,
                // the last response is not a redirect, or there was none
                Err(
                    RedirectError::NotRedirect(_)
                    | RedirectError::NoResponse(_),
                ) => return,
                Err(e) => {
                    reply["stopped"] = json!(e.to_string());
                    return;
                }
            };
            // Do not write another hop before checking the limit above.
            let next = match redirect::write_hop(&info, next).await {
                Ok(next) => next,
                Err(e) => {
                    reply["stopped"] = json!(e.to_string());
                    return;
                }
            };
            describe(&next, reply);
            info = next;
            match self
                .send_within(&info, deadline, session.take())
                .await
            {
                Ok((size, next_session)) => {
                    session = next_session;
                    reply["size"] = json!(size);
                    reply["hops"] = json!(hop);
                }
                Err(e) => {
                    reply["error"] = json!(e.to_string());
                    reply["size"] = json!(0);
                    return;
                }
            }
        }
    }

    /// Drops handles whose WebSocket task has already exited.
    ///
    /// The task returns when the server closes the stream or when the task
    /// errors. Neither path tells the UI, so the handle would otherwise stay
    /// in `ws_handles` for the process lifetime.
    fn reap_finished_ws(&mut self) {
        let before = self.ws_handles.len();
        self.ws_handles
            .retain(|ws| !ws.handle.is_finished());
        let reaped = before - self.ws_handles.len();
        if reaped > 0 {
            trace!("ws reaped| {}", reaped);
        }
    }

    /// Runs the initial repeater state machine (`RepeaterConnState`).
    async fn establish_conn(
        &self,
        info: SendInfo,
    ) -> Result<RepeaterConnState, RepeaterError> {
        trace!(
            "send metadata| is_h2={:?} has_h2_info={}",
            info.is_h2,
            info.h2_info.is_some()
        );
        ensure_h2_tls(&info)?;
        let rconn = RepeaterConn::<ZStream>::try_from(info)?;
        let mut state = RepeaterConnState::EstablishServerConn(rconn);
        loop {
            state = state.next().await?;
            if let RepeaterConnState::NeedConnector(rconn) = state {
                state = RepeaterConnState::EncryptConnection(
                    rconn,
                    self.tls_connector.clone(),
                );
                continue;
            }
            if state.is_ended() {
                return Ok(state);
            }
        }
    }

    pub async fn get_response(
        &mut self,
        msg: RepeaterMsg,
    ) -> Result<Option<String>, RepeaterError> {
        self.reap_finished_ws();
        use Operation::*;
        let output: Option<Value> = match msg.operation {
            // Forwards `info` and returns the resulting reply.
            //
            // `handle_commander_ui()` already returns a `UiReply`, so the
            // result is returned directly.
            Forward(info) => {
                if let UiReply::Reply(_, result) =
                    self.handle_commander_ui(info).await?
                {
                    return Ok(Some(result));
                }
                None
            }
            Encode {
                codec,
                data,
            } => {
                let result = perform_codec_op(true, &codec, data.as_bytes())?;
                Some(result)
            }
            Decode {
                codec,
                data,
            } => {
                let result = perform_codec_op(false, &codec, data.as_bytes())?;
                Some(result)
            }

            // Sends a request and measures the response.
            Send(info) => {
                let info = redirect::prepare_send(info).await?;
                let start_time = Instant::now();
                let deadline = start_time + SEND_TIMEOUT;

                let (size, h2_session) = self
                    .send_within(&info, deadline, None)
                    .await?;

                let mut reply = json!({"size": size});
                describe(&info, &mut reply);
                if info.follow != FollowMode::Never {
                    self.follow_chain(info, deadline, &mut reply, h2_session)
                        .await;
                }
                let time = start_time.elapsed().as_millis() as u64;
                if reply.get("error").is_none() {
                    reply["time"] = json!(time);
                }

                trace!("size| {}", reply["size"]);
                trace!("time| {}", time);

                Some(reply)
            }

            // Builds the redirect target from the current exchange and
            // sends it.
            //
            // A send failure is part of the reply, so the UI can still open
            // the request that was built.
            Follow(info) => {
                // an explicit request, so the follow mode does not apply
                let next = redirect::build_hop(info, redirect::Policy::Manual)
                    .await?;
                let mut reply = json!({});
                describe(&next, &mut reply);

                let start_time = Instant::now();
                match self
                    .send_within(&next, start_time + SEND_TIMEOUT, None)
                    .await
                {
                    Ok((size, _)) => {
                        reply["size"] = json!(size);
                        reply["time"] =
                            json!(start_time.elapsed().as_millis() as u64);
                    }
                    Err(e) => reply["error"] = json!(e.to_string()),
                }
                Some(reply)
            }

            // Establishes a WebSocket repeater session.
            WsEstablish(info) => {
                let handle = match self.establish_conn(info).await? {
                    RepeaterConnState::HandleTcp(conn) => {
                        spawn_repeater_ws(
                            conn,
                            self.ws_index,
                            &self.ws_tracker,
                            self.ws_token.clone(),
                        )
                        .await
                    }
                    RepeaterConnState::HandleTls(conn) => {
                        spawn_repeater_ws(
                            conn,
                            self.ws_index,
                            &self.ws_tracker,
                            self.ws_token.clone(),
                        )
                        .await
                    }
                    RepeaterConnState::HandleH2(_) => {
                        return Err(RepeaterError::H2WsUnsupported);
                    }
                    _ => unreachable!(),
                }?;

                self.ws_handles.push(handle);
                let output = Some(json!({"id": self.ws_index}));
                self.ws_index += 1;
                output
            }

            // Sends a WebSocket frame to session `id`.
            //
            // `is_bin` selects the binary opcode.
            WsSend {
                id,
                is_bin,
            } => {
                trace!("ws send| {}", id);
                self.ws_handles
                    .iter_mut()
                    .find(|handle| handle.id == id)
                    .ok_or(RepeaterError::WsIdNotFound(id))?
                    .send(RepeaterWsMsg::Read {
                        is_bin,
                    })
                    .await?;
                None
            }

            // Closes WebSocket session `id`.
            //
            // The task may already be gone after a server close or task
            // error, so closing an unknown ID is a no-op.
            WsClose(id) => {
                let index = self
                    .ws_handles
                    .iter()
                    .position(|handler| handler.id == id);
                if let Some(index) = index {
                    let handler = self.ws_handles.swap_remove(index);
                    let _ = handler.send(RepeaterWsMsg::Close).await;
                    let _ = handler.handle.await;
                    trace!("ws closed| {}", id);
                }
                None
            }
            Close => {
                trace!("ui close");
                return Err(UnixSockError::Closed.into());
            }
        };
        Ok(output.map(|s| s.to_string()))
    }
}

impl Debug for RepeaterHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "repeater")
    }
}

impl Drop for RepeaterHandler {
    fn drop(&mut self) {
        self.ws_token.cancel();
        self.ws_tracker.close();
    }
}
