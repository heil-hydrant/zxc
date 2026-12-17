pub mod additional_handler_info;
pub mod error;
pub mod handlers;
pub mod role;
pub mod transition;

use std::fmt::Display;

use bytes::BytesMut;
pub use error::ProxyStateError;
pub use role::GetRole;
pub use transition::*;

use crate::async_step::AsyncStep;
use crate::commander::*;
use crate::interceptor::*;
use crate::proxy::prelude::*;

// All possible Handler States
// In order
pub enum ProxyState<T> {
    Receive(T),
    // log
    ShouldLog(T),
    WriteHistory(T),
    Log(T),
    // intercept
    ShouldIntercept(T),
    Intercept(T),
    // resume
    ResumeIntercept(T),
    ReadModFile(T, ResumeInfo),
    UpdateMsg(T, BytesMut, ResumeInfo),
    ReWrite(T, ResumeInfo),
    NewConnection(T, ServerInfoJson), // reconnect to a new upstream destination
    Send(T),
    Drop(T),
    End(T),
    SwitchProtocol(T, Protocol),     // http only
    ServerClose(T, ProxyStateError), // http only
}

impl<T> AsyncStep for ProxyState<T>
where
    Self: Sized,
    T: AddRaw
        + BytesToMsg
        + CanCommunicate
        + CanLog
        + DropMsg
        + AttachFile
        + GetHistory
        + GetRole
        + Id
        + Intercept
        + Log
        + MsgToBytes
        + ReadWrite<State = Self>
        + Rewrite
        + SendHistory
        + ShouldIntercept
        + ShouldLog
        + ShouldRewrite
        + UpdateLogExt
        + UpdateResumeInfo,
    <T as ReadWrite>::Error: Into<ProxyStateError>,
{
    type Error = ProxyStateError;

    async fn next(self) -> Result<Self, Self::Error>
    where
        Self: Sized,
    {
        use ProxyState::*;
        match self {
            // 1. Read -> ShouldLog | ServerClose
            Receive(conn) => conn.read().await.map_err(Into::into),
            // 2. ShouldLog -> WriteHistory | Send
            ShouldLog(conn) => should_log(conn).await,
            // 3. WriteHistory -> Log
            WriteHistory(conn) => write_history(conn).await,
            // 4. Log -> ShouldIntercept
            Log(conn) => write_log(conn).await,
            // 5. ShouldIntercept -> Intercept | Send
            ShouldIntercept(conn) => should_intercept(conn).await,
            // 6. Intercept -> ResumeIntercept | Drop
            Intercept(conn) => intercept(conn).await,
            // 7. Drop -> End
            Drop(conn) => {
                T::continue_on_drop()?;
                Ok(Receive(conn))
            }
            // 8. ResumeIntercept -> ReadModFile | NewConnection | Send
            ResumeIntercept(conn) => resume_intercept(conn).await,
            // 9. ReadModFile -> UpdateFrame | Send
            ReadModFile(conn, resume_info) => {
                read_mod_file(conn, resume_info).await
            }
            // 10. UpdateFrame -> ReWrite | Send
            UpdateMsg(conn, buf, resume_info) => {
                update_msg(conn, buf, resume_info)
            }
            // 11. ReWrite -> Send
            ReWrite(conn, resume_info) => rewrite_log(conn, resume_info).await,
            // 12. Send -> End | ReadFail | Read (full duplex)
            Send(conn) => conn.write().await.map_err(Into::into),
            _ => Ok(self),
        }
    }

    fn is_ended(&self) -> bool {
        matches!(self, Self::End(_))
            || matches!(self, Self::ServerClose(_, _))
            || matches!(self, Self::NewConnection(_, _))
    }
}

impl<T> Display for ProxyState<T>
where
    T: GetRole,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use ProxyState::*;
        let (conn, val) = match self {
            Receive(conn) => (conn, "receive"),
            ShouldLog(conn) => (conn, "should_log"),
            WriteHistory(conn) => (conn, "write_history"),
            Log(conn) => (conn, "log"),
            ShouldIntercept(conn) => (conn, "should_intercept"),
            Intercept(conn) => (conn, "intercept"),
            ResumeIntercept(conn) => (conn, "resume_intercept"),
            ReadModFile(conn, _) => (conn, "read_mod_file"),
            UpdateMsg(conn, ..) => (conn, "update_frame"),
            ReWrite(conn, _) => (conn, "rewrite"),
            Send(conn) => (conn, "send"),
            SwitchProtocol(conn, _) => (conn, "switch_protocol"),
            Drop(conn) => (conn, "drop"),
            End(conn) => (conn, "end"),
            NewConnection(conn, _) => (conn, "new_connection"),
            ServerClose(conn, _) => (conn, "server_close"),
        };
        write!(f, "[{}::{}]", conn.role(), val)
    }
}
