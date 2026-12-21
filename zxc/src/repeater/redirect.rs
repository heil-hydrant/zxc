use std::io;
use std::path::{Path, PathBuf};

use bytes::BytesMut;
use header_plz::const_headers::{
    AUTHORIZATION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, EXPECT, HOST, LOCATION, PROXY_AUTHORIZATION, TRAILER, TRANSFER_ENCODING
};
use header_plz::method::Method;
use http_plz::{OneRequest, OneResponse};
use thiserror::Error;
use tokio::fs;
use url::{Position, Url};

use crate::forward_info::H2Info;
use crate::io::file_attr::{clear_request_attrs, set_attr, set_h2_attr};
use crate::io::read_file;
use crate::proxy::ServerInfoJson;
use crate::proxy::server_info::scheme::Scheme;
use crate::repeater::prelude::*;

const HOPS_DIR: &str = "hops";

#[derive(Debug, Error)]
pub enum RedirectError {
    #[error("no response to follow")]
    NoResponse(#[source] io::Error),
    #[error("parse: {0}")]
    Parse(&'static str),
    #[error("not a redirect: {0}")]
    NotRedirect(u16),
    #[error("redirect has no usable Location")]
    BadLocation,
    #[error("redirect target equals request url")]
    SameUrl,
    #[error("redirect to {0} is off-site")]
    OffSite(String),
    #[error("redirect io: {0}")]
    Io(#[from] io::Error),
}

/// Status and `Location` of a redirect response.
/// Returns `NotRedirect` for anything else and `BadLocation` for a missing,
/// empty or non-UTF-8 header.
///
/// In:  HTTP/1.1 301 Moved Permanently
///      Location: https://b.test:8443/next
///
/// Out: Ok((301, "https://b.test:8443/next"))
fn parse_redirect(
    response: &OneResponse,
) -> Result<(u16, &str), RedirectError> {
    let status: u16 = response
        .status()
        .map_err(|_| RedirectError::Parse("status"))?
        .into();
    if !matches!(status, 301 | 302 | 303 | 307 | 308) {
        return Err(RedirectError::NotRedirect(status));
    }
    let location = response
        .header_map()
        .value_of_key(LOCATION)
        .and_then(|v| std::str::from_utf8(v).ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or(RedirectError::BadLocation)?;
    Ok((status, location))
}

/// The logical URL of the current request: `:authority`/`:scheme` for H2,
/// otherwise an absolute request-target or `Host`, falling back to the
/// connection's own target.
fn logical_url(
    request: &OneRequest,
    info: &SendInfo,
) -> Result<Url, RedirectError> {
    let is_h2 = info.is_h2 == Some(true);
    let line = request.message_head().info_line();
    let uri = line.uri_as_string();
    let absolute = Url::parse(&uri)
        .ok()
        .filter(|u| Scheme::try_from(u.scheme()).is_ok() && u.has_host());
    let h2_info = info.h2_info.as_ref();
    // scheme
    let scheme = if is_h2 {
        h2_info.and_then(H2Info::scheme)
    } else {
        absolute.as_ref().map(|u| u.scheme())
    }
    .and_then(|u| Scheme::try_from(u).ok())
    .unwrap_or_else(|| {
        if info.server_info.is_tls() {
            Scheme::Https
        } else {
            Scheme::Http
        }
    });

    let mut base = match (!is_h2, absolute) {
        (true, Some(absolute)) => absolute,
        (_, absolute) => {
            use std::borrow::Cow;
            let authority = h2_info
                .and_then(H2Info::authority)
                .filter(|s| is_h2 && !s.is_empty())
                .map(Cow::Borrowed)
                .or_else(|| {
                    absolute.as_ref().map(|u| {
                        Cow::Borrowed(
                            &u[Position::BeforeHost..Position::AfterPort],
                        )
                    })
                })
                .or_else(|| {
                    request
                        .header_map()
                        .value_of_key(HOST)
                        .map(|v| {
                            String::from_utf8_lossy(v)
                                .trim()
                                .to_string()
                                .into()
                        })
                })
                .unwrap_or_else(|| Cow::Borrowed(&info.server_info.host));
            let mut origin = Url::parse(&format!("{scheme}://{authority}"))
                .ok()
                .filter(Url::has_host)
                .ok_or(RedirectError::Parse("request url"))?;
            if uri == "*" {
                origin.set_path("/");
                origin.set_query(None);
            } else {
                let (path, query) = match uri.split_once('?') {
                    Some((path, query)) => (path, Some(query)),
                    None => (uri.as_ref(), None),
                };
                origin.set_path(path);
                origin.set_query(query);
            }
            origin
        }
    };
    strip_userinfo_and_fragment(&mut base);
    Ok(base)
}

/// Resolves `Location` against `base` and rejects anything that is not a
/// usable HTTP(S) target, including a same-page fragment.
fn resolve_target(base: &Url, location: &str) -> Result<Url, RedirectError> {
    if location.starts_with('#') {
        return Err(RedirectError::SameUrl);
    }
    let mut target = base
        .join(location)
        .ok()
        .filter(|u| {
            Scheme::try_from(u.scheme()).is_ok()
                && u.has_host()
                && u.port() != Some(0)
        })
        .ok_or(RedirectError::BadLocation)?;
    strip_userinfo_and_fragment(&mut target);
    Ok(target)
}

/// 301/302 rewrite POST to GET
/// 303 rewrites anything but HEAD to GET
/// both drop the body and its framing headers
/// 307/308 keep method and body.
fn rewrite_method_and_body(request: &mut OneRequest, status: u16) {
    let method = request.method_enum();
    let to_get = match status {
        301 | 302 => method == Method::POST,
        303 => method != Method::HEAD,
        _ => false,
    };
    if !to_get {
        return;
    }
    if method != Method::GET {
        request
            .message_head_mut()
            .info_line_mut()
            .set_method(Method::GET);
    }
    request.take_body();
    let headers = request.header_map_mut();
    for key in [
        CONTENT_ENCODING,
        CONTENT_LENGTH,
        CONTENT_TYPE,
        EXPECT,
        TRAILER,
        TRANSFER_ENCODING,
    ] {
        headers.remove_header_on_key_all(key);
    }
}

/// Rebuilds the connection target for a redirect.
/// Same-origin keeps the current one
/// new origin drops credentials and SNI unless the host is unchanged over HTTPS.
fn redirect_server_info(
    request: &mut OneRequest,
    info: &SendInfo,
    base: &Url,
    target: &Url,
    new_authority: &str,
    same_origin: bool,
) -> ServerInfoJson {
    if same_origin {
        return info.server_info.clone();
    }
    let headers = request.header_map_mut();
    headers.remove_header_on_key_all(AUTHORIZATION);
    headers.remove_header_on_key_all(PROXY_AUTHORIZATION);
    headers.remove_header_on_key_all(COOKIE);
    if !headers.update_header_value_on_key_all(HOST, new_authority.as_bytes())
        && info.is_h2 != Some(true)
    {
        request.insert_header(HOST, new_authority.as_bytes());
    }

    let host = format!(
        "{}:{}",
        target.host_str().unwrap_or_default(),
        target
            .port_or_known_default()
            .unwrap_or_default()
    );
    let scheme = Scheme::try_from(target.scheme()).unwrap_or(Scheme::Https);

    let sni = (scheme == Scheme::Https && base.host() == target.host())
        .then(|| info.server_info.sni.clone())
        .flatten();

    ServerInfoJson::new(host, scheme, sni)
}

/// H2 pseudo-headers for the next hop: unchanged on the same origin,
/// retargeted on a new one.
fn redirect_h2_info(
    is_h2: bool,
    same_origin: bool,
    authority: &str,
    scheme: Option<Scheme>,
    new_authority: &str,
    target: &Url,
) -> Option<H2Info> {
    if !is_h2 {
        return None;
    }
    let (authority, scheme) = if same_origin {
        (authority, scheme)
    } else {
        (new_authority, Scheme::try_from(target.scheme()).ok())
    };
    Some(H2Info::new(
        Some(authority.to_string()),
        scheme.map(|s| s.to_string()),
    ))
}

fn next_request(
    request: BytesMut,
    response: BytesMut,
    info: &SendInfo,
) -> Result<NextHop, RedirectError> {
    let response = OneResponse::try_from(response)
        .map_err(|_| RedirectError::Parse("response"))?;
    let mut request = OneRequest::try_from(request)
        .map_err(|_| RedirectError::Parse("request"))?;

    let (status, location) = parse_redirect(&response)?;

    let base = logical_url(&request, info)?;
    let target = resolve_target(&base, location)?;
    let same_origin = base.origin() == target.origin();
    let new_authority = &target[Position::BeforeHost..Position::AfterPort];

    rewrite_method_and_body(&mut request, status);
    request
        .message_head_mut()
        .info_line_mut()
        .set_uri(
            target[Position::BeforePath..Position::AfterQuery].as_bytes(),
        );

    let server_info = redirect_server_info(
        &mut request,
        info,
        &base,
        &target,
        new_authority,
        same_origin,
    );

    let is_h2 = info.is_h2 == Some(true);
    let h2 = info.h2_info.as_ref();
    let h2_info = redirect_h2_info(
        is_h2,
        same_origin,
        h2.and_then(H2Info::authority)
            .filter(|s| !s.is_empty())
            .unwrap_or(&base[Position::BeforeHost..Position::AfterPort]),
        h2.and_then(H2Info::scheme)
            .and_then(|s| Scheme::try_from(s).ok())
            .or_else(|| Scheme::try_from(base.scheme()).ok()),
        new_authority,
        &target,
    );

    Ok(NextHop {
        request: request.into_bytes(),
        server_info,
        h2_info,
        from: base,
        target,
    })
}

/// The next request of a redirect chain and where to send it.
pub struct NextHop {
    request: BytesMut,           // rewritten request bytes
    server_info: ServerInfoJson, // next upstream address/scheme/SNI
    h2_info: Option<H2Info>,     // next H2 :authority/:scheme, if H2
    from: Url, // logical URL of the request that produced the response
    target: Url, // logical URL to request next
}

/// Which redirect targets may be requested.
pub enum Policy {
    /// The user asked for this hop with `RepeaterFollow`.
    Manual,
    /// `Send` is following on its own.
    Auto(FollowMode),
}

impl Policy {
    /// Rejects cross-host targets for automatic `OnSite` following.
    ///
    /// `Manual` and `Always` accept any target; this check is reached only
    /// for automatic chains.
    fn check(&self, from: &Url, target: &Url) -> Result<(), RedirectError> {
        match self {
            Policy::Auto(FollowMode::OnSite)
                if from.host() != target.host() =>
            {
                Err(RedirectError::OffSite(target.to_string()))
            }
            _ => Ok(()),
        }
    }
}

/// Returns the sibling `rep.res` path for a request file.
fn response_path(file: &Path) -> PathBuf {
    file.with_file_name(REPEATER_HTTP_FILENAME_RES)
}

/// Strips userinfo and any fragment, so neither affects origin comparison
/// or `Location` resolution.
fn strip_userinfo_and_fragment(url: &mut Url) {
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_fragment(None);
}

/// Splits a request path into the repeater directory and its hop number.
fn root_and_hop(file: &Path) -> (PathBuf, usize) {
    let dir = file.parent().unwrap_or(Path::new(""));
    let hop = dir
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.parse::<usize>().ok())
        .filter(|hop| *hop > 0);
    if let (Some(hops), Some(hop)) = (dir.parent(), hop)
        && hops
            .file_name()
            .and_then(|name| name.to_str())
            == Some(HOPS_DIR)
    {
        let root = hops.parent().unwrap_or(Path::new(""));
        return (root.to_path_buf(), hop);
    }
    (dir.to_path_buf(), 0)
}

/// Removes a file or directory, treating "not found" as success.
async fn remove_if_present(
    result: io::Result<()>,
) -> Result<(), RedirectError> {
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Removes numeric hop directories greater than `hop`. With `hop == 0`
/// (a fresh root send) this removes every saved hop, since all of them
/// are numbered above zero.
async fn remove_hops_after(
    root: &Path,
    hop: usize,
) -> Result<(), RedirectError> {
    use tokio::fs::remove_dir_all;
    if hop == 0 {
        return remove_if_present(remove_dir_all(root.join(HOPS_DIR)).await)
            .await;
    }
    let mut entries = match fs::read_dir(root.join(HOPS_DIR)).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let Some(n) = name
            .to_str()
            .and_then(|name| name.parse::<usize>().ok())
        else {
            continue;
        };
        if n > hop {
            remove_if_present(remove_dir_all(entry.path()).await).await?;
        }
    }
    Ok(())
}

/// Clears old request metadata, then writes HTTP or H2 attributes.
async fn set_request_attrs(
    file: &Path,
    server_info: &ServerInfoJson,
    is_h2: bool,
    h2_info: Option<&H2Info>,
) {
    // Metadata only; a filesystem without xattr support must not block
    if let Err(e) = clear_request_attrs(file).await {
        tracing::warn!("redirect xattr clear| {}", e);
    }
    let attr = if is_h2 {
        set_h2_attr(file, server_info.clone(), h2_info).await
    } else {
        set_attr(file, server_info.clone()).await
    };
    if let Err(e) = attr {
        tracing::warn!("redirect xattr| {}", e);
    }
}

/// Clears the previous cycle and updates request metadata before a send.
///
/// A root request removes the old response and the whole `hops` directory.
/// A send from a saved hop removes its response and any later hops.
pub async fn prepare_send(info: SendInfo) -> Result<SendInfo, RedirectError> {
    let (root, hop) = root_and_hop(&info.file);
    remove_if_present(fs::remove_file(response_path(&info.file)).await)
        .await?;
    remove_hops_after(&root, hop).await?;
    set_request_attrs(
        &info.file,
        &info.server_info,
        info.is_h2 == Some(true),
        info.h2_info.as_ref(),
    )
    .await;
    Ok(info)
}

/// Reads the current hop response and resolves the next hop without writing.
///
/// Reads both current request and response files and delegates status,
/// `Location`, and rewrite handling to `next_request`.
pub async fn prepare_hop(
    info: &SendInfo,
    policy: &Policy,
) -> Result<NextHop, RedirectError> {
    use tokio::fs::File;
    let response_file = response_path(&info.file);
    let mut response_file = File::open(response_file)
        .await
        .map_err(RedirectError::NoResponse)?;
    let mut response = BytesMut::new();
    read_file(&mut response_file, &mut response)
        .await
        .map_err(RedirectError::NoResponse)?;
    let mut request_file = File::open(&info.file).await?;
    let mut request = BytesMut::new();
    read_file(&mut request_file, &mut request).await?;
    let next = next_request(request, response, info)?;
    // checked before anything is written to disk
    policy.check(&next.from, &next.target)?;
    Ok(next)
}

/// Writes the next hop as `hops/<n>/rep.req` and returns what to send.
///
/// Removes any later saved hops first, writes the rewritten request and its
/// metadata, and returns a send with `update: false` so the exact redirect
/// bytes are sent without normalization.
pub async fn write_hop(
    info: &SendInfo,
    next: NextHop,
) -> Result<SendInfo, RedirectError> {
    let (root, hop) = root_and_hop(&info.file);
    let dir = root
        .join(HOPS_DIR)
        .join((hop + 1).to_string());
    let file = dir.join(REPEATER_HTTP_FILENAME_REQ);
    remove_hops_after(&root, hop).await?;
    fs::create_dir_all(&dir).await?;
    fs::write(&file, &next.request).await?;
    set_request_attrs(
        &file,
        &next.server_info,
        info.is_h2 == Some(true),
        next.h2_info.as_ref(),
    )
    .await;

    Ok(SendInfo {
        file,
        // send exactly what was written
        update: Some(false),
        server_info: next.server_info,
        is_h2: info.is_h2,
        h2_info: next.h2_info,
        follow: info.follow,
    })
}

/// Resolves, checks and writes the next hop exchange.
///
/// Used by explicit `Follow`: `prepare_hop` validates the target with the
/// supplied policy before `write_hop` persists it.
pub async fn build_hop(
    info: SendInfo,
    policy: Policy,
) -> Result<SendInfo, RedirectError> {
    let next = prepare_hop(&info, &policy).await?;
    write_hop(&info, next).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    fn info(http: bool, is_h2: bool) -> SendInfo {
        SendInfo {
            file: PathBuf::from("r-1/rep.req"),
            update: None,
            server_info: ServerInfoJson {
                host: "10.0.0.1:443".to_string(),
                http: http.then_some(true),
                sni: Some("a.test".to_string()),
            },
            is_h2: Some(is_h2),
            h2_info: None,
            follow: FollowMode::Never,
        }
    }

    const POST: &str = "POST /a/login?x=1 HTTP/1.1\r\n\
                        Host: a.test\r\n\
                        Cookie: s=1\r\n\
                        authorization: Bearer t\r\n\
                        Content-Type: text/plain\r\n\
                        Content-Length: 5\r\n\r\n\
                        hello";

    fn run(status: u16, location: &str) -> Result<NextHop, RedirectError> {
        let response =
            format!("HTTP/1.1 {status} X\r\nLocation: {location}\r\n\r\n");
        next_request(
            BytesMut::from(POST),
            BytesMut::from(response.as_str()),
            &info(false, false),
        )
    }

    #[test]
    fn post_302_becomes_get_and_keeps_target() {
        let next = run(302, "home").unwrap();
        assert_eq!(
            next.request,
            "GET /a/home HTTP/1.1\r\nHost: a.test\r\nCookie: s=1\r\n\
             authorization: Bearer t\r\n\r\n"
        );
        assert_eq!(next.server_info.host, "10.0.0.1:443");
        assert_eq!(next.server_info.sni.as_deref(), Some("a.test"));
    }

    #[test]
    fn status_307_keeps_every_other_byte() {
        let next = run(307, "/b").unwrap();
        assert_eq!(next.request, POST.replace("/a/login?x=1", "/b"));
    }

    #[test]
    fn new_origin_drops_credentials() {
        let next = run(307, "http://user:pass@B.TEST:8080/c#frag").unwrap();
        assert_eq!(
            next.request,
            "POST /c HTTP/1.1\r\nHost: b.test:8080\r\n\
             Content-Type: text/plain\r\nContent-Length: 5\r\n\r\nhello"
        );
        assert_eq!(next.server_info.host, "b.test:8080");
        assert_eq!(next.server_info.http, Some(true));
        assert_eq!(next.server_info.sni, None);
    }

    #[test]
    fn same_origin_ignores_case_and_default_port() {
        let next = run(307, "HTTPS://A.TEST:443/b").unwrap();
        assert_eq!(next.request, POST.replace("/a/login?x=1", "/b"));
        assert_eq!(next.server_info.host, "10.0.0.1:443");
        assert_eq!(next.server_info.sni.as_deref(), Some("a.test"));
        assert_eq!(next.target.to_string(), "https://a.test/b");
    }

    #[test]
    fn new_origin_uses_explicit_effective_port_and_ipv6() {
        let next = run(307, "https://b.test/c").unwrap();
        assert_eq!(next.target.to_string(), "https://b.test/c");
        assert_eq!(next.server_info.host, "b.test:443");
        assert_eq!(next.server_info.http, None);

        let next = run(307, "HTTPS://[2001:DB8::1]:443/c").unwrap();
        assert_eq!(next.target.to_string(), "https://[2001:db8::1]/c");
        assert_eq!(next.server_info.host, "[2001:db8::1]:443");
        assert_eq!(next.server_info.http, None);
        assert!(
            next.request
                .starts_with(b"POST /c HTTP/1.1\r\nHost: [2001:db8::1]\r\n")
        );
    }

    #[test]
    fn h2_sets_pseudo_headers() {
        let next = next_request(
            BytesMut::from("GET / HTTP/2\r\nhost: a.test\r\n\r\n"),
            BytesMut::from("HTTP/2 301\r\nlocation: https://b.test/n\r\n\r\n"),
            &info(false, true),
        )
        .unwrap();
        let h2 = next.h2_info.unwrap();
        assert_eq!(h2.authority(), Some("b.test"));
        assert_eq!(h2.scheme(), Some("https"));
        assert!(
            next.request
                .starts_with(b"GET /n HTTP/2\r\n")
        );
    }

    #[test]
    fn h2_empty_pseudo_headers_fall_back() {
        let mut empty_h2 = info(false, true);
        empty_h2.h2_info =
            Some(H2Info::new(Some(String::new()), Some(String::new())));
        let next = next_request(
            BytesMut::from("GET / HTTP/2\r\nhost: a.test\r\n\r\n"),
            BytesMut::from("HTTP/2 301\r\nlocation: /n\r\n\r\n"),
            &empty_h2,
        )
        .unwrap();
        let h2 = next.h2_info.unwrap();
        assert_eq!(h2.authority(), Some("a.test"));
        assert_eq!(h2.scheme(), Some("https"));
    }

    #[test]
    fn absolute_request_uri_keeps_its_scheme() {
        let next = next_request(
            BytesMut::from(
                "GET http://b.test/a HTTP/1.1\r\nHost: b.test\r\n\r\n",
            ),
            BytesMut::from("HTTP/1.1 302 Found\r\nLocation: /n\r\n\r\n"),
            &info(false, false),
        )
        .unwrap();
        assert_eq!(next.from.scheme(), "http");
        assert_eq!(next.target.to_string(), "http://b.test/n");
    }

    #[test]
    fn rejects_non_redirect_and_bad_location() {
        assert!(matches!(
            run(200, "/b"),
            Err(RedirectError::NotRedirect(200))
        ));
        assert!(matches!(
            run(302, "ftp://b.test/"),
            Err(RedirectError::BadLocation)
        ));
        assert!(matches!(
            run(302, "mailto:x@b.test"),
            Err(RedirectError::BadLocation)
        ));
        assert!(matches!(
            run(302, "http://b.test:99999/"),
            Err(RedirectError::BadLocation)
        ));
        assert!(matches!(
            run(302, "//:80/x"),
            Err(RedirectError::BadLocation)
        ));
    }

    #[tokio::test]
    async fn prepare_send_clears_previous_cycle() {
        let fixture = TestDir::with_history("redirect_prepare_send").unwrap();
        let root = fixture.path().join("r-1");
        std::fs::create_dir_all(root.join("hops/1")).unwrap();
        std::fs::write(root.join("rep.req"), POST).unwrap();
        std::fs::write(root.join("rep.res"), "HTTP/1.1 200 OK\r\n\r\n")
            .unwrap();
        std::fs::write(root.join("hops/1/rep.req"), POST).unwrap();
        std::fs::write(
            root.join("hops/1/rep.res"),
            "HTTP/1.1 302 Found\r\n\r\n",
        )
        .unwrap();

        let mut first = info(false, false);
        first.file = root.join("rep.req");
        let sent = prepare_send(first).await.unwrap();

        assert_eq!(sent.file, root.join("rep.req"));
        assert_eq!(std::fs::read(&sent.file).unwrap(), POST.as_bytes());
        assert!(!root.join("rep.res").exists());
        assert!(!root.join("hops").exists());

        std::fs::write(
            root.join("rep.res"),
            "HTTP/1.1 302 Found\r\nLocation: /n\r\n\r\n",
        )
        .unwrap();
        let next = build_hop(sent, Policy::Manual)
            .await
            .unwrap();
        assert_eq!(next.file, root.join("hops/1/rep.req"));
    }

    #[tokio::test]
    async fn follow_saves_each_hop_pair() {
        let fixture = TestDir::with_history("redirect_saved_hops").unwrap();
        let root = fixture.path().join("r-1");
        std::fs::create_dir_all(&root).unwrap();
        let first_res = "HTTP/1.1 302 Found\r\nLocation: /n\r\n\r\n";
        std::fs::write(root.join("rep.req"), POST).unwrap();
        std::fs::write(root.join("rep.res"), first_res).unwrap();

        let mut first = info(false, false);
        first.file = root.join("rep.req");
        let second = build_hop(first, Policy::Manual)
            .await
            .unwrap();

        assert_eq!(second.file, root.join("hops/1/rep.req"));
        assert_eq!(
            std::fs::read(&second.file).unwrap(),
            b"GET /n HTTP/1.1\r\nHost: a.test\r\nCookie: s=1\r\n\
              authorization: Bearer t\r\n\r\n"
        );
        assert_eq!(
            std::fs::read(root.join("rep.req")).unwrap(),
            POST.as_bytes()
        );
        assert_eq!(
            std::fs::read(root.join("rep.res")).unwrap(),
            first_res.as_bytes()
        );
        assert!(!root.join("hops/1/rep.res").exists());

        let second_res =
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /next\r\n\r\n";
        std::fs::write(root.join("hops/1/rep.res"), second_res).unwrap();
        let third = build_hop(second, Policy::Manual)
            .await
            .unwrap();

        assert_eq!(third.file, root.join("hops/2/rep.req"));
        assert_eq!(
            std::fs::read(&third.file).unwrap(),
            b"GET /next HTTP/1.1\r\nHost: a.test\r\nCookie: s=1\r\n\
              authorization: Bearer t\r\n\r\n"
        );
        assert_eq!(
            std::fs::read(root.join("hops/1/rep.req")).unwrap(),
            b"GET /n HTTP/1.1\r\nHost: a.test\r\nCookie: s=1\r\n\
              authorization: Bearer t\r\n\r\n"
        );
        assert_eq!(
            std::fs::read(root.join("hops/1/rep.res")).unwrap(),
            second_res.as_bytes()
        );

        let final_res = "HTTP/1.1 200 OK\r\n\r\n";
        std::fs::write(root.join("hops/2/rep.res"), final_res).unwrap();
        let err = build_hop(third, Policy::Manual)
            .await
            .unwrap_err();
        assert!(matches!(err, RedirectError::NotRedirect(200)));
        assert_eq!(
            std::fs::read(root.join("hops/2/rep.req")).unwrap(),
            b"GET /next HTTP/1.1\r\nHost: a.test\r\nCookie: s=1\r\n\
              authorization: Bearer t\r\n\r\n"
        );
        assert_eq!(
            std::fs::read(root.join("hops/2/rep.res")).unwrap(),
            final_res.as_bytes()
        );
    }

    #[tokio::test]
    async fn prepare_hop_does_not_write() {
        let fixture = TestDir::with_history("redirect_prepare").unwrap();
        let root = fixture.path().join("r-1");
        std::fs::create_dir_all(&root).unwrap();
        let redirect = "HTTP/1.1 302 Found\r\nLocation: /n\r\n\r\n";
        std::fs::write(root.join("rep.req"), POST).unwrap();
        std::fs::write(root.join("rep.res"), redirect).unwrap();

        let mut first = info(false, false);
        first.file = root.join("rep.req");
        let next = prepare_hop(&first, &Policy::Manual)
            .await
            .unwrap();
        assert_eq!(next.target.to_string(), "https://a.test/n");
        assert_eq!(
            std::fs::read(root.join("rep.req")).unwrap(),
            POST.as_bytes()
        );
        assert_eq!(
            std::fs::read(root.join("rep.res")).unwrap(),
            redirect.as_bytes()
        );
        assert!(!root.join("hops").exists());
    }

    #[tokio::test]
    async fn failed_manual_follow_keeps_current_hop() {
        let fixture = TestDir::with_history("redirect_failed_follow").unwrap();
        let root = fixture.path().join("r-1");
        let final_res = "HTTP/1.1 200 OK\r\n\r\n";
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("rep.req"), POST).unwrap();
        std::fs::write(root.join("rep.res"), final_res).unwrap();

        let mut first = info(false, false);
        first.file = root.join("rep.req");
        let err = build_hop(first, Policy::Manual)
            .await
            .unwrap_err();
        assert!(matches!(err, RedirectError::NotRedirect(200)));
        assert_eq!(
            std::fs::read(root.join("rep.req")).unwrap(),
            POST.as_bytes()
        );
        assert_eq!(
            std::fs::read(root.join("rep.res")).unwrap(),
            final_res.as_bytes()
        );
        assert!(!root.join("hops").exists());
    }

    #[tokio::test]
    async fn prepare_send_from_hop_removes_later_hops() {
        let fixture = TestDir::with_history("redirect_hop_reset").unwrap();
        let root = fixture.path().join("r-1");
        std::fs::create_dir_all(root.join("hops/1")).unwrap();
        std::fs::create_dir_all(root.join("hops/3")).unwrap();
        std::fs::write(root.join("hops/1/rep.req"), POST).unwrap();
        std::fs::write(root.join("hops/1/rep.res"), "HTTP/1.1 200 OK\r\n\r\n")
            .unwrap();
        std::fs::write(root.join("hops/3/rep.req"), POST).unwrap();

        let mut first = info(false, false);
        first.file = root.join("hops/1/rep.req");
        let sent = prepare_send(first).await.unwrap();

        assert_eq!(sent.file, root.join("hops/1/rep.req"));
        assert!(root.join("hops/1/rep.req").exists());
        assert!(!root.join("hops/1/rep.res").exists());
        assert!(!root.join("hops/3").exists());
    }

    #[test]
    fn double_slash_request_path_stays_on_origin() {
        let next = next_request(
            BytesMut::from(
                "GET //evil.test/x HTTP/1.1\r\n\
                 Host: a.test\r\n\
                 Authorization: Bearer t\r\n\
                 Cookie: s=1\r\n\r\n",
            ),
            BytesMut::from("HTTP/1.1 302 Found\r\nLocation: /n\r\n\r\n"),
            &info(false, false),
        )
        .unwrap();
        assert_eq!(next.from.host_str(), Some("a.test"));
        assert_eq!(next.from.path(), "//evil.test/x");
        assert_eq!(next.target.to_string(), "https://a.test/n");
        assert_eq!(next.server_info.host, "10.0.0.1:443");
        assert_eq!(
            next.request,
            "GET /n HTTP/1.1\r\nHost: a.test\r\n\
             Authorization: Bearer t\r\nCookie: s=1\r\n\r\n"
        );
    }

    #[test]
    fn absolute_request_with_double_slash_path_stays_on_origin() {
        let next = next_request(
            BytesMut::from(
                "GET http://a.test//evil.test/x HTTP/1.1\r\n\
                 Host: a.test\r\n\r\n",
            ),
            BytesMut::from("HTTP/1.1 302 Found\r\nLocation: /n\r\n\r\n"),
            &info(false, false),
        )
        .unwrap();
        assert_eq!(next.from.host_str(), Some("a.test"));
        assert_eq!(next.from.path(), "//evil.test/x");
        assert_eq!(next.target.to_string(), "http://a.test/n");
        assert_eq!(next.server_info.host, "10.0.0.1:443");
    }

    #[test]
    fn backslash_request_path_stays_on_origin() {
        let next = next_request(
            BytesMut::from(
                "GET /\\evil.test/x HTTP/1.1\r\nHost: a.test\r\n\r\n",
            ),
            BytesMut::from("HTTP/1.1 302 Found\r\nLocation: /n\r\n\r\n"),
            &info(false, false),
        )
        .unwrap();
        assert_eq!(next.from.host_str(), Some("a.test"));
        assert_eq!(next.from.path(), "//evil.test/x");
        assert_eq!(next.target.to_string(), "https://a.test/n");
    }

    #[test]
    fn h2_double_slash_path_stays_on_origin() {
        let next = next_request(
            BytesMut::from("GET //evil.test/x HTTP/2\r\nhost: a.test\r\n\r\n"),
            BytesMut::from("HTTP/2 301\r\nlocation: /n\r\n\r\n"),
            &info(false, true),
        )
        .unwrap();
        assert_eq!(next.from.host_str(), Some("a.test"));
        assert_eq!(next.target.to_string(), "https://a.test/n");
        let h2 = next.h2_info.unwrap();
        assert_eq!(h2.authority(), Some("a.test"));
        assert_eq!(h2.scheme(), Some("https"));
        assert_eq!(next.server_info.host, "10.0.0.1:443");
    }

    #[test]
    fn protocol_relative_location_switches_authority() {
        let next = run(307, "//b.test/c").unwrap();
        assert_eq!(next.from.host_str(), Some("a.test"));
        assert_eq!(next.target.to_string(), "https://b.test/c");
        assert_eq!(next.server_info.host, "b.test:443");
        assert_eq!(next.server_info.sni, None);
        assert!(
            next.request
                .starts_with(b"POST /c HTTP/1.1\r\nHost: b.test\r\n")
        );
    }

    #[test]
    fn unsupported_absolute_target_keeps_request_authority() {
        let next = next_request(
            BytesMut::from(
                "GET ftp://evil.test/x HTTP/1.1\r\nHost: a.test\r\n\r\n",
            ),
            BytesMut::from("HTTP/1.1 302 Found\r\nLocation: /n\r\n\r\n"),
            &info(false, false),
        )
        .unwrap();
        assert_eq!(next.from.host_str(), Some("a.test"));
        assert_eq!(next.target.to_string(), "https://a.test/n");
        assert_eq!(next.server_info.host, "10.0.0.1:443");
    }

    #[test]
    fn rejects_port_zero_and_fragment_only_targets() {
        assert!(matches!(
            run(302, "http://b.test:0/"),
            Err(RedirectError::BadLocation)
        ));
        assert!(matches!(run(302, "#frag"), Err(RedirectError::SameUrl)));
    }

    #[test]
    fn star_target_resolves_from_origin_root() {
        let next = next_request(
            BytesMut::from("OPTIONS * HTTP/1.1\r\nHost: a.test\r\n\r\n"),
            BytesMut::from("HTTP/1.1 302 Found\r\nLocation: ?q=1\r\n\r\n"),
            &info(false, false),
        )
        .unwrap();
        assert_eq!(next.target.to_string(), "https://a.test/?q=1");
    }

    #[test]
    fn new_origin_updates_every_host_header() {
        let next = next_request(
            BytesMut::from(
                "GET /a HTTP/1.1\r\nHost: a.test\r\n\
                 Host: stale.test\r\n\r\n",
            ),
            BytesMut::from(
                "HTTP/1.1 302 Found\r\nLocation: http://b.test/c\r\n\r\n",
            ),
            &info(false, false),
        )
        .unwrap();
        let request = String::from_utf8_lossy(&next.request);
        assert!(!request.contains("stale.test"));
        assert_eq!(request.matches("Host: b.test").count(), 2);
    }

    #[test]
    fn body_headers_are_removed_when_redirect_becomes_get() {
        let next = next_request(
            BytesMut::from(
                "POST /a HTTP/1.1\r\nHost: a.test\r\n\
                 Content-Length: 0\r\nContent-Encoding: gzip\r\n\
                 Expect: 100-continue\r\nTrailer: X-Sum\r\n\r\n",
            ),
            BytesMut::from("HTTP/1.1 302 Found\r\nLocation: /b\r\n\r\n"),
            &info(false, false),
        )
        .unwrap();
        let request = String::from_utf8_lossy(&next.request);
        assert!(request.starts_with("GET /b HTTP/1.1\r\n"));
        let lower = request.to_ascii_lowercase();
        assert!(!lower.contains("content-encoding:"));
        assert!(!lower.contains("expect:"));
        assert!(!lower.contains("trailer:"));
    }

    #[test]
    fn same_host_port_change_keeps_custom_sni() {
        let mut custom = info(false, false);
        custom.server_info.sni = Some("custom.test".to_string());
        let next = next_request(
            BytesMut::from(POST),
            BytesMut::from(
                "HTTP/1.1 307 Temporary Redirect\r\n\
                 Location: https://a.test:8443/b\r\n\r\n",
            ),
            &custom,
        )
        .unwrap();
        assert_eq!(next.server_info.host, "a.test:8443");
        assert_eq!(next.server_info.sni.as_deref(), Some("custom.test"));
    }

    #[test]
    fn modes_limit_the_target() {
        let from = Url::parse("http://a.test/").unwrap();
        let same = Url::parse("https://a.test:8443/x").unwrap();
        let other = Url::parse("https://b.test/x").unwrap();
        let on_site = Policy::Auto(FollowMode::OnSite);
        assert!(on_site.check(&from, &same).is_ok());
        assert!(matches!(
            on_site.check(&from, &other),
            Err(RedirectError::OffSite(_))
        ));
        let always = Policy::Auto(FollowMode::Always);
        assert!(always.check(&from, &other).is_ok());
    }
}
