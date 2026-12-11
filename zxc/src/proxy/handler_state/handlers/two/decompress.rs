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
    let body_headers = message.parse_body_headers();
    message.set_body_headers(body_headers);
    message
        .try_decompress(buf)
        .map_err(Http2Error::Decompress)
}
