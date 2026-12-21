use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::connection::Roneone;
use crate::async_step::async_run;
use crate::io::*;
use crate::proxy::*;
use crate::repeater::prelude::*;

pub async fn handle_http<T>(
    conn: RepeaterConn<T>,
) -> Result<Roneone<T>, ProtocolError>
where
    T: AsyncWriteExt + AsyncReadExt + Unpin,
{
    let file = open_rw(&conn.path).await?;
    let one: Roneone<T> = Roneone::from((conn, file));
    let state = RepeaterState::ReadFromFile(one);
    match async_run(state).await? {
        RepeaterState::End(hconn) => Ok(hconn),
        _ => {
            unreachable!();
        }
    }
}
