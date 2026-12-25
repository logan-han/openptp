//! The `openptp://` URI scheme serving camera media to the webview without base64 overhead.
//!
//! URLs (macOS/Linux form; Windows would be `http://openptp.localhost/...`):
//! - `openptp://localhost/<session>/thumb/<handle>?v=<cache-buster>`   oriented JPEG thumbnail
//! - `openptp://localhost/<session>/preview/<handle>?v=<cache-buster>` oriented JPEG preview
//! - `openptp://localhost/<session>/full/<handle>?v=<cache-buster>`    the JPEG at full size,
//!   turned by its EXIF orientation
//!
//! The cache-buster `v` is opaque: it is never parsed or validated, so the UI can append to it
//! (the viewer adds "~retryN" to force a fresh request).
//!
//! Responses: 200 image/jpeg with `Cache-Control: max-age=31536000, immutable` (the session
//! and cache-buster make URLs unique), 404 when there is no image (the UI shows a
//! placeholder), 409 when `<session>` is not the current connection, 503 when disconnected,
//! 500 otherwise. A URL that isn't a media URL gets 400, a method other than GET or HEAD 405.
//! Failures carry a short plain-text body and `Cache-Control: no-store`, so the webview asks
//! again next time. Every response has `Access-Control-Allow-Origin: *`. Requests run on the
//! async runtime, never on the main thread.

use std::future::Future;

use openptp_core::ErrorKind;
use percent_encoding::percent_decode_str;
use tauri::http::header::{
    HeaderValue, ACCESS_CONTROL_ALLOW_ORIGIN, ALLOW, CACHE_CONTROL, CONTENT_TYPE,
};
use tauri::http::{Method, Request, Response, StatusCode, Uri};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};
use tracing::{debug, error, warn};

use crate::panic_guard::catch_panic;
use crate::state::{AppState, MediaError, MediaKind};

/// The scheme name registered with the webview.
pub const SCHEME: &str = "openptp";

const IMMUTABLE: &str = "max-age=31536000, immutable";

/// A parsed media URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaRequest {
    pub session: u64,
    pub kind: MediaKind,
    pub handle: u32,
}

/// The protocol handler registered with `register_asynchronous_uri_scheme_protocol`.
pub fn handle<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = ctx.app_handle().clone();
    let (parts, _body) = request.into_parts();
    tauri::async_runtime::spawn(async move {
        let answer = async {
            match app.try_state::<AppState>() {
                Some(state) => {
                    respond(&parts.method, &parts.uri, |req| {
                        state.image(req.kind, req.session, req.handle)
                    })
                    .await
                }
                None => failure(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "OpenPTP is still starting.",
                    false,
                ),
            }
        };
        let response = catch_panic(answer).await.unwrap_or_else(|message| {
            error!(uri = %parts.uri, %message, "a media request panicked");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong in OpenPTP.",
                false,
            )
        });
        responder.respond(response);
    });
}

/// The response to a request for `uri`, with `fetch` producing the picture.
pub async fn respond<F, Fut>(method: &Method, uri: &Uri, fetch: F) -> Response<Vec<u8>>
where
    F: FnOnce(MediaRequest) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, MediaError>>,
{
    let head = *method == Method::HEAD;
    if !head && *method != Method::GET {
        let mut response = failure(
            StatusCode::METHOD_NOT_ALLOWED,
            "Only GET and HEAD are supported.",
            false,
        );
        response
            .headers_mut()
            .insert(ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }
    let Some(request) = parse_path(uri.path()) else {
        debug!(%uri, "not a media URL");
        return failure(
            StatusCode::BAD_REQUEST,
            "This isn't an OpenPTP media address.",
            head,
        );
    };
    match fetch(request).await {
        Ok(bytes) => image(bytes, head),
        Err(err) => {
            let status = status_for(&err);
            if status == StatusCode::INTERNAL_SERVER_ERROR {
                if let MediaError::Failed(core) = &err {
                    warn!(%uri, error = %core, detail = ?core.detail, "a media request failed");
                }
            } else {
                debug!(
                    %uri,
                    status = status.as_u16(),
                    reason = ?err,
                    "no picture for a media request"
                );
            }
            failure(status, &message_for(&err), head)
        }
    }
}

/// `/<session>/<thumb|preview|full>/<handle>`. The host and the query don't matter: both URL forms
/// share the path, and `v` only keeps the webview from reusing a picture of another file.
pub fn parse_path(path: &str) -> Option<MediaRequest> {
    let mut segments = path.strip_prefix('/')?.split('/');
    let session = number(segments.next()?)?;
    let kind = match decode(segments.next()?)?.as_str() {
        "thumb" => MediaKind::Thumb,
        "preview" => MediaKind::Preview,
        "full" => MediaKind::Full,
        _ => return None,
    };
    let handle = number(segments.next()?)?;
    if segments.next().is_some() {
        return None;
    }
    Some(MediaRequest {
        session,
        kind,
        handle,
    })
}

/// The status for a request that produced no picture.
pub fn status_for(err: &MediaError) -> StatusCode {
    match err {
        MediaError::NotConnected => StatusCode::SERVICE_UNAVAILABLE,
        MediaError::StaleSession => StatusCode::CONFLICT,
        MediaError::UnknownHandle | MediaError::NoImage => StatusCode::NOT_FOUND,
        MediaError::Failed(core) => match core.kind {
            // Nothing to show for this file, and asking again won't change that.
            ErrorKind::Unsupported | ErrorKind::NotFound | ErrorKind::Image => {
                StatusCode::NOT_FOUND
            }
            ErrorKind::NotConnected | ErrorKind::Disconnected | ErrorKind::Cancelled => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        },
    }
}

fn message_for(err: &MediaError) -> String {
    match err {
        MediaError::NotConnected => "No camera is connected.".to_string(),
        MediaError::StaleSession => "This picture is from an earlier connection.".to_string(),
        MediaError::UnknownHandle => "This file is no longer on the camera.".to_string(),
        MediaError::NoImage => "There's no picture for this file.".to_string(),
        MediaError::Failed(core) => core.message.clone(),
    }
}

/// A decimal number made of ASCII digits only (`str::parse` would also take a leading `+`).
fn number<T: std::str::FromStr>(segment: &str) -> Option<T> {
    let text = decode(segment)?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn decode(segment: &str) -> Option<String> {
    percent_decode_str(segment)
        .decode_utf8()
        .ok()
        .map(|text| text.into_owned())
}

fn image(bytes: Vec<u8>, head: bool) -> Response<Vec<u8>> {
    let mut response = Response::new(if head { Vec::new() } else { bytes });
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
    headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    response
}

fn failure(status: StatusCode, message: &str, head: bool) -> Response<Vec<u8>> {
    let body = if head {
        Vec::new()
    } else {
        message.as_bytes().to_vec()
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    response
}

#[cfg(test)]
mod tests {
    use openptp_core::CoreError;

    use super::*;

    fn parse(url: &str) -> Option<MediaRequest> {
        let uri: Uri = url.parse().expect("a valid URI");
        parse_path(uri.path())
    }

    fn request(session: u64, kind: MediaKind, handle: u32) -> Option<MediaRequest> {
        Some(MediaRequest {
            session,
            kind,
            handle,
        })
    }

    #[test]
    fn both_url_forms() {
        let expected = request(1730688000123, MediaKind::Thumb, 42);
        assert_eq!(
            parse("openptp://localhost/1730688000123/thumb/42?v=123456-IMG_1234.JPG"),
            expected
        );
        assert_eq!(
            parse("http://openptp.localhost/1730688000123/thumb/42?v=123456-IMG_1234.JPG"),
            expected
        );
        assert_eq!(
            parse("https://openptp.localhost/1730688000123/thumb/42"),
            expected
        );
        assert_eq!(
            parse("openptp://localhost/7/preview/4294967295?v=a%20b"),
            request(7, MediaKind::Preview, u32::MAX)
        );
        assert_eq!(
            parse("openptp://localhost/7/full/42?v=1-R.JPG"),
            request(7, MediaKind::Full, 42)
        );
        assert_eq!(
            parse("openptp://localhost/7/thumb/0"),
            request(7, MediaKind::Thumb, 0)
        );
    }

    #[test]
    fn percent_encoded_segments() {
        assert_eq!(
            parse("openptp://localhost/%37/%74humb/%34%32"),
            request(7, MediaKind::Thumb, 42)
        );
    }

    #[test]
    fn rejects_anything_else() {
        for url in [
            "openptp://localhost/",
            "openptp://localhost/7",
            "openptp://localhost/7/thumb",
            "openptp://localhost/7/thumb/",
            "openptp://localhost/7/thumb/42/",
            "openptp://localhost/7/thumb/42/extra",
            "openptp://localhost/7/original/42",
            "openptp://localhost/7/THUMB/42",
            "openptp://localhost/x/thumb/42",
            "openptp://localhost/7/thumb/x",
            "openptp://localhost/+7/thumb/42",
            "openptp://localhost/7/thumb/-1",
            "openptp://localhost/7/thumb/4294967296",
            "openptp://localhost/18446744073709551616/thumb/1",
            "openptp://localhost/7/thumb/4%2B2",
            "openptp://localhost//7/thumb/42",
            "openptp://localhost/7/thumb/%FF",
        ] {
            assert_eq!(parse(url), None, "{url}");
        }
        assert_eq!(parse_path(""), None);
        assert_eq!(parse_path("7/thumb/42"), None);
    }

    #[test]
    fn statuses() {
        let failed = |kind| MediaError::Failed(CoreError::new(kind, "Something happened."));
        let cases = [
            (MediaError::NotConnected, 503),
            (MediaError::StaleSession, 409),
            (MediaError::UnknownHandle, 404),
            (MediaError::NoImage, 404),
            (failed(ErrorKind::Unsupported), 404),
            (failed(ErrorKind::NotFound), 404),
            (failed(ErrorKind::Image), 404),
            (failed(ErrorKind::NotConnected), 503),
            (failed(ErrorKind::Disconnected), 503),
            (failed(ErrorKind::Cancelled), 503),
            (failed(ErrorKind::Timeout), 500),
            (failed(ErrorKind::Busy), 500),
            (failed(ErrorKind::Protocol), 500),
            (failed(ErrorKind::Io), 500),
            (failed(ErrorKind::Internal), 500),
        ];
        for (err, status) in cases {
            assert_eq!(status_for(&err).as_u16(), status, "{err:?}");
        }
    }

    fn header<'a>(response: &'a Response<Vec<u8>>, name: &str) -> &'a str {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }

    async fn answer(
        method: Method,
        url: &str,
        result: Result<Vec<u8>, MediaError>,
    ) -> Response<Vec<u8>> {
        let uri: Uri = url.parse().unwrap();
        respond(&method, &uri, |_| async move { result }).await
    }

    #[tokio::test]
    async fn serves_pictures_as_immutable_jpegs() {
        let uri: Uri = "openptp://localhost/9/preview/77?v=1-R.JPG"
            .parse()
            .unwrap();
        let mut asked = None;
        let response = respond(&Method::GET, &uri, |req| {
            asked = Some(req);
            async { Ok(vec![0xFF, 0xD8, 0xFF]) }
        })
        .await;
        assert_eq!(asked, request(9, MediaKind::Preview, 77));
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.body(), &[0xFF, 0xD8, 0xFF]);
        assert_eq!(header(&response, "content-type"), "image/jpeg");
        assert_eq!(
            header(&response, "cache-control"),
            "max-age=31536000, immutable"
        );
        assert_eq!(header(&response, "access-control-allow-origin"), "*");

        let head = answer(
            Method::HEAD,
            "openptp://localhost/9/preview/77",
            Ok(vec![1, 2, 3]),
        )
        .await;
        assert_eq!(head.status(), StatusCode::OK);
        assert!(head.body().is_empty());
    }

    #[tokio::test]
    async fn failures_are_short_text_and_not_cached() {
        let stale = answer(
            Method::GET,
            "openptp://localhost/9/thumb/1",
            Err(MediaError::StaleSession),
        )
        .await;
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        assert_eq!(header(&stale, "content-type"), "text/plain; charset=utf-8");
        assert_eq!(header(&stale, "cache-control"), "no-store");
        assert_eq!(stale.body(), b"This picture is from an earlier connection.");

        let failed = MediaError::Failed(CoreError::new(
            ErrorKind::Timeout,
            "The camera didn't respond in time.",
        ));
        let slow = answer(Method::GET, "openptp://localhost/9/thumb/1", Err(failed)).await;
        assert_eq!(slow.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(slow.body(), b"The camera didn't respond in time.");

        let head = answer(
            Method::HEAD,
            "openptp://localhost/9/thumb/1",
            Err(MediaError::NoImage),
        )
        .await;
        assert_eq!(head.status(), StatusCode::NOT_FOUND);
        assert!(head.body().is_empty());
    }

    #[tokio::test]
    async fn malformed_urls_and_methods_never_reach_the_camera() {
        let uri: Uri = "openptp://localhost/9/thumbnail/1".parse().unwrap();
        let response = respond(&Method::GET, &uri, |_| async {
            panic!("the camera must not be asked");
        })
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let uri: Uri = "openptp://localhost/9/thumb/1".parse().unwrap();
        let response = respond(&Method::POST, &uri, |_| async {
            panic!("the camera must not be asked");
        })
        .await;
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(header(&response, "allow"), "GET, HEAD");
    }
}
