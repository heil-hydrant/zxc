use bytes::BytesMut;
use decompression_plz::DecompressTrait;
use header_plz::body_headers::parse::ParseBodyHeaders;
use header_plz::const_headers::CONTENT_LENGTH;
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
    let Some(body) = message.body_as_ref() else {
        return Ok(());
    };
    let body_len = body.len();
    if body_len == 0 {
        return Ok(());
    }

    match message.parse_body_headers() {
        Some(body_headers)
            if body_headers.content_encoding.is_some()
                || body_headers.transfer_encoding.is_some() =>
        {
            message.set_body_headers(Some(body_headers));
            message
                .try_decompress(buf)
                .map_err(Http2Error::Decompress)
        }
        // `decompression-plz` skips `UpdateContentLength` for uncompressed HTTP/2
        // messages because `HeaderMap` never sets `TransferType::Close`. Ensure
        // non-empty bodies have `content-length` before history logging and grep.
        _ => {
            if !message
                .headers()
                .has_key(CONTENT_LENGTH)
            {
                message
                    .header_map_as_mut()
                    .insert(CONTENT_LENGTH, body_len.to_string().as_bytes());
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use header_plz::const_headers::{CONTENT_ENCODING, CONTENT_TYPE};
    use header_plz::{HeaderMap, Method};
    use http_plz::{Request, Response};

    use super::*;

    // gzip("hello")
    const GZIP_HELLO: &[u8] = &[
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xcb,
        0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00, 0x86, 0xa6, 0x10, 0x36, 0x05,
        0x00, 0x00, 0x00,
    ];

    #[test]
    fn adds_content_length_for_uncompressed_response_with_content_type() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, b"text/html; charset=utf-8");
        let mut resp = Response::builder()
            .status(200)
            .headers(headers)
            .body(BytesMut::from("hello world"))
            .build()
            .unwrap();
        let mut buf = BytesMut::new();

        decompress(&mut resp, &mut buf).unwrap();

        assert_eq!(resp.content_length(), Some(&b"11"[..]));
    }

    #[test]
    fn adds_content_length_for_uncompressed_response_without_body_headers() {
        let mut resp = Response::builder()
            .status(200)
            .body(BytesMut::from("hello"))
            .build()
            .unwrap();
        let mut buf = BytesMut::new();

        decompress(&mut resp, &mut buf).unwrap();

        assert_eq!(resp.content_length(), Some(&b"5"[..]));
    }

    #[test]
    fn adds_content_length_for_uncompressed_request() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, b"application/json");
        let mut req = Request::builder()
            .method(Method::POST)
            .headers(headers)
            .body(BytesMut::from(r#"{"a":1}"#))
            .build();
        let mut buf = BytesMut::new();

        decompress(&mut req, &mut buf).unwrap();

        assert_eq!(
            req.headers()
                .value_of_key(CONTENT_LENGTH),
            Some(&b"7"[..])
        );
    }

    #[test]
    fn preserves_existing_content_length() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, b"text/plain");
        headers.insert(CONTENT_LENGTH, b"5");
        let mut resp = Response::builder()
            .status(200)
            .headers(headers)
            .body(BytesMut::from("hello"))
            .build()
            .unwrap();
        let mut buf = BytesMut::new();

        decompress(&mut resp, &mut buf).unwrap();

        assert_eq!(resp.content_length(), Some(&b"5"[..]));
        assert_eq!(
            resp.headers()
                .header_key_position_all(CONTENT_LENGTH)
                .count(),
            1
        );
    }

    #[test]
    fn compressed_response_sets_decompressed_length_once() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, b"text/plain");
        headers.insert(CONTENT_ENCODING, b"gzip");
        let mut resp = Response::builder()
            .status(200)
            .headers(headers)
            .body(BytesMut::from(GZIP_HELLO))
            .build()
            .unwrap();
        let mut buf = BytesMut::new();

        decompress(&mut resp, &mut buf).unwrap();

        assert_eq!(resp.body_as_ref().unwrap().as_ref(), b"hello");
        assert_eq!(resp.content_length(), Some(&b"5"[..]));
        assert_eq!(
            resp.headers()
                .header_key_position_all(CONTENT_LENGTH)
                .count(),
            1
        );
    }

    #[test]
    fn skips_content_length_when_body_absent_or_empty() {
        let mut no_body = Response::builder()
            .status(204)
            .build()
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, b"text/plain");
        let mut empty_body = Response::builder()
            .status(200)
            .headers(headers)
            .body(BytesMut::new())
            .build()
            .unwrap();
        let mut buf = BytesMut::new();

        decompress(&mut no_body, &mut buf).unwrap();
        decompress(&mut empty_body, &mut buf).unwrap();

        assert_eq!(no_body.content_length(), None);
        assert_eq!(empty_body.content_length(), None);
    }
}
