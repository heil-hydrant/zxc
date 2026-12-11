use bytes::BytesMut;
use header_plz::body_headers::parse::ParseBodyHeaders;
use http_plz::Message;

use super::error::Http2Error;

pub fn decompress<T>(
    message: &mut Message<T>,
    buf: &mut BytesMut,
) -> Result<(), Http2Error>
where
    T: std::fmt::Debug,
    Message<T>: ParseBodyHeaders,
{
    let Some(body_headers) = message.parse_body_headers() else {
        return Ok(());
    };

    message.set_body_headers(Some(body_headers));
    message
        .try_decompress(buf)
        .map_err(Http2Error::Decompress)
}
