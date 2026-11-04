//! The `grab://` URI scheme serving camera media to the webview without base64 overhead.
//!
//! URLs (macOS/Linux form; Windows would be `http://grab.localhost/...`):
//! - `grab://localhost/<session>/thumb/<handle>?v=<cache-buster>`   oriented JPEG thumbnail
//! - `grab://localhost/<session>/preview/<handle>?v=<cache-buster>` oriented JPEG preview
//!
//! Responses: 200 image/jpeg with `Cache-Control: max-age=31536000, immutable` (the session
//! and cache-buster make URLs unique), 404 when there is no image (the UI shows a
//! placeholder), 409 when `<session>` is not the current connection, 503 when disconnected,
//! 500 otherwise. Requests run on the async runtime, never on the main thread.
