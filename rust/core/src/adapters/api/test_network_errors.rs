//! Test-only sources of real network errors.
//!
//! Each helper makes one request against a socket on this machine that fails in a
//! known way and returns the resulting `reqwest` error, wrapped as the API ports
//! return it. Fakes use them to fail a call with exactly what the app would see.

use std::time::Duration;

use tokio::{io::AsyncReadExt, net::TcpListener};

use crate::ports::api::ApiClientError;

/// The request could not connect (connection refused): the port was free a moment
/// ago and nothing listens on it. Classified as never sent.
pub(crate) async fn connect_error() -> ApiClientError {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    drop(listener);
    request_error(&format!("http://{addr}/"), Duration::from_secs(5)).await
}

/// The server read the request and closed the connection without answering
/// ("connection closed before message completed"). Classified as maybe sent.
pub(crate) async fn closed_connection_error() -> ApiClientError {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0_u8; 4096];
            let _ = stream.read(&mut buf).await;
            // Dropping the stream closes the connection with no response.
        }
    });
    request_error(&format!("http://{addr}/"), Duration::from_secs(5)).await
}

/// The server accepted the request and never answered within the client's
/// timeout. Classified as maybe sent.
pub(crate) async fn timeout_error() -> ApiClientError {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0_u8; 4096];
            let _ = stream.read(&mut buf).await;
            // Hold the connection open, silent, well past the client timeout.
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
    request_error(&format!("http://{addr}/"), Duration::from_millis(200)).await
}

/// Sends one GET to `url` with `timeout` and returns its error; panics if it
/// unexpectedly succeeds.
async fn request_error(url: &str, timeout: Duration) -> ApiClientError {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .expect("client");
    match client.get(url).send().await {
        Ok(response) => panic!("expected a network error, got {}", response.status()),
        Err(error) => ApiClientError::Transport(error),
    }
}
