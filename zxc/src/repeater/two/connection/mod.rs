use std::path::PathBuf;

use bytes::BytesMut;
use http_plz::Request;
use tokio::fs::File;
use two_plz::client::{ClientConnection, ResponseFuture, SendRequest};
use zxc_derive::FileBuf;

use crate::CAPACITY_2MB;
use crate::forward_info::H2Info;
use crate::repeater::prelude::*;

mod pipeline;

// repeater h2 handler struct
#[derive(FileBuf)]
pub(crate) struct Rh2<T> {
    buf: BytesMut,
    path: PathBuf,
    stream: Option<T>,
    file: File,
    payload: Option<BytesMut>,
    update: bool,
    h2_info: Option<H2Info>,
    pending_request: Option<Request>,
    client_conn: Option<ClientConnection<T>>,
    send_request: Option<SendRequest>,
    response_future: Option<ResponseFuture>,
}

impl<T> Rh2<T> {
    pub fn get_payload(&mut self) -> Option<BytesMut> {
        self.payload.take()
    }

    /// Builds a state from an established session instead of a fresh stream.
    pub(crate) fn with_session(
        path: PathBuf,
        file: File,
        update: bool,
        h2_info: Option<H2Info>,
        session: H2Session<T>,
    ) -> Self {
        Self {
            buf: BytesMut::with_capacity(CAPACITY_2MB),
            path,
            stream: None,
            file,
            payload: None,
            update,
            h2_info,
            pending_request: None,
            client_conn: Some(session.client_conn),
            send_request: Some(session.send_request),
            response_future: None,
        }
    }

    /// Returns the live session after a completed exchange.
    pub(crate) fn take_session(&mut self) -> Option<H2Session<T>> {
        match (self.client_conn.take(), self.send_request.take()) {
            (Some(client_conn), Some(send_request)) => Some(H2Session {
                client_conn,
                send_request,
            }),
            _ => None,
        }
    }
}

// Convert (RepeaterConn<T>, File) -> Rh2<T>
impl<T> From<(RepeaterConn<T>, File)> for Rh2<T> {
    fn from((conn, file): (RepeaterConn<T>, File)) -> Self {
        Self {
            buf: BytesMut::with_capacity(CAPACITY_2MB),
            path: conn.path,
            stream: Some(conn.stream),
            file,
            payload: None,
            update: conn.update,
            h2_info: conn.h2_info,
            pending_request: None,
            client_conn: None,
            send_request: None,
            response_future: None,
        }
    }
}

/// A live H2 connection that later redirect hops may reuse.
pub struct H2Session<T> {
    client_conn: ClientConnection<T>,
    send_request: SendRequest,
}

impl<T> H2Session<T> {
    #[cfg(test)]
    pub(crate) fn new(
        client_conn: ClientConnection<T>,
        send_request: SendRequest,
    ) -> Self {
        Self {
            client_conn,
            send_request,
        }
    }
}
