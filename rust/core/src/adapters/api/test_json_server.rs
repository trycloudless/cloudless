//! Test-only HTTP server that answers every request with one fixed JSON body.
//!
//! Lets adapter tests run the real HTTP + JSON path (`reqwest` and serde) against
//! a response a newer server could send, without a database or the API server.

use base64::Engine;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use crate::adapters::api::http_api_with_auth::HttpApi;

/// Starts the server on a free local port and returns an [`HttpApi`] pointed at
/// it, signed in with an access token that won't expire during the test (so no
/// refresh call is made). The server runs until the test's runtime ends.
pub(crate) async fn start_json_server(body: String) -> HttpApi {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let body = body.clone();
            tokio::spawn(async move {
                // One request per connection is enough: read the head (and any
                // small body) and answer. The client opens a new connection
                // after `connection: close`.
                let mut buf = [0_u8; 8192];
                let _ = stream.read(&mut buf).await;
                let msg = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(msg.as_bytes()).await;
            });
        }
    });
    let url = reqwest::Url::parse(&format!("http://{addr}/")).expect("url");
    let api = HttpApi::new(url);
    // Unsigned JWT-shaped token; the client only reads `exp`.
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"exp":4102444800}"#);
    api.set_tokens(format!("e30.{payload}.sig"), "refresh".to_string())
        .await;
    api
}
