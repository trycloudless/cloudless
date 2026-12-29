use api_types::error::ApiError;

pub mod backup_config_api_port;
pub mod backup_job_api_port;
pub mod blog_api_port;
pub mod capabilities_api_port;
pub mod chunk_api_port;
pub mod dashboard_api_port;
pub mod email_template_api_port;
pub mod encrypted_dek_api_port;
pub mod gc_api_port;
pub mod local_device_api_port;
pub mod policy_api_port;
pub mod recovery_export_api_port;
pub mod remote_file_version_api_port;
pub mod remote_storage_api_port;
pub mod restore_job_api_port;
pub mod security_event_api_port;
pub mod user_api_port;

#[derive(Debug, thiserror::Error)]
pub enum ApiClientError {
    #[error("transport error")]
    Transport(#[from] reqwest::Error),
    #[error("Invalid Url {0}")]
    InvalidUrl(String),
    #[error("{0}")]
    Api(ApiError),
}

pub type ApiResult<T> = Result<T, ApiClientError>;

/// How a request that failed on the network failed, as far as the client can tell.
///
/// Used to decide whether a call may be sent again (see
/// `applications::backup::api_retry`): a request that never left the device can
/// always be sent again, one that may have reached the server only when the
/// endpoint is safe to repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransientNetworkError {
    /// The connection could not be opened (refused, unreachable, DNS, TLS
    /// handshake): the request never reached the server.
    NotSent,
    /// The connection broke or timed out after the request may have been sent,
    /// for example "connection closed before message completed" on a pooled
    /// connection that died while the phone was locked. The server may have
    /// applied the request.
    MaybeSent,
}

impl ApiClientError {
    /// The transient network failure this error is, or `None` when it is not a
    /// network failure at all (an HTTP error response such as 401/409/500, an
    /// invalid URL, an unreadable response body). See [`classify_transport_error`].
    pub fn transient_network_error(&self) -> Option<TransientNetworkError> {
        match self {
            ApiClientError::Transport(error) => classify_transport_error(error),
            ApiClientError::InvalidUrl(_) | ApiClientError::Api(_) => None,
        }
    }
}

/// Text hyper gives when a connection closed while a response was awaited. It is
/// already a send error in reqwest; matched as well so the check does not depend
/// on which reqwest error kind wraps it.
const CONNECTION_CLOSED_TEXT: &str = "connection closed before message completed";

/// Sorts a `reqwest` error into a [`TransientNetworkError`], or `None` when
/// retrying cannot help.
///
/// - A connect error means the request never left: [`TransientNetworkError::NotSent`].
/// - A timeout, a send error, a body read error, or a connection reset/closed
///   anywhere in the error chain: [`TransientNetworkError::MaybeSent`].
/// - A request that could not be built, a redirect loop, an HTTP status error or
///   a body that would not decode: `None`. These are bugs or server answers, not
///   network trouble, and sending again gives the same result.
///
/// HTTP error responses never get here: they are [`ApiClientError::Api`].
pub fn classify_transport_error(error: &reqwest::Error) -> Option<TransientNetworkError> {
    if error.is_builder() || error.is_redirect() || error.is_status() || error.is_decode() {
        return None;
    }
    if error.is_connect() {
        return Some(TransientNetworkError::NotSent);
    }
    if error.is_timeout()
        || error.is_request()
        || error.is_body()
        || chain_has_broken_connection(error)
    {
        return Some(TransientNetworkError::MaybeSent);
    }
    None
}

/// True when an error in the source chain of `error` is a broken connection: an
/// I/O reset, abort, broken pipe, unexpected end of stream or timeout, or hyper's
/// "connection closed before message completed".
fn chain_has_broken_connection(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(err) = current {
        if let Some(io) = err.downcast_ref::<std::io::Error>()
            && matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::NotConnected
            )
        {
            return true;
        }
        if err.to_string().contains(CONNECTION_CLOSED_TEXT) {
            return true;
        }
        current = err.source();
    }
    false
}

#[cfg(test)]
mod tests {
    //! The errors are real `reqwest` errors from sockets on this machine, so the
    //! tests check the classification of exactly what the app would see.

    use super::*;
    use crate::adapters::api::test_network_errors::{
        closed_connection_error, connect_error, timeout_error,
    };
    use api_types::error::ApiError;

    /// A refused connection is "never sent": the only kind of failure that is
    /// safe to retry even for an endpoint that must not run twice.
    #[tokio::test]
    async fn refused_connection_is_not_sent() {
        let error = connect_error().await;
        assert_eq!(
            error.transient_network_error(),
            Some(TransientNetworkError::NotSent),
            "{error:?}"
        );
    }

    /// The server took the request and closed the connection without an answer:
    /// what a dead pooled connection looks like after the phone was locked. The
    /// server may have applied the request, so it is "maybe sent".
    #[tokio::test]
    async fn connection_closed_before_the_answer_is_maybe_sent() {
        let error = closed_connection_error().await;
        assert_eq!(
            error.transient_network_error(),
            Some(TransientNetworkError::MaybeSent),
            "{error:?}"
        );
    }

    /// A request that timed out may still be running on the server.
    #[tokio::test]
    async fn timeout_is_maybe_sent() {
        let error = timeout_error().await;
        assert_eq!(
            error.transient_network_error(),
            Some(TransientNetworkError::MaybeSent),
            "{error:?}"
        );
    }

    /// HTTP answers from the server (401, 409, 500 ...) and client-side bugs are
    /// never treated as network trouble: retrying them cannot help, and 401 has
    /// its own refresh-and-retry in `HttpApi`.
    #[test]
    fn api_answers_and_bad_urls_are_not_transient() {
        let answers = [
            ApiError::Unauthorized,
            ApiError::Forbidden,
            ApiError::Internal,
            ApiError::conflict("taken"),
        ];
        for answer in answers {
            assert_eq!(ApiClientError::Api(answer).transient_network_error(), None);
        }
        assert_eq!(
            ApiClientError::InvalidUrl("x".into()).transient_network_error(),
            None
        );
    }

    /// A broken connection is recognised anywhere in an error chain, by I/O kind
    /// or by hyper's text; an unrelated error is not.
    #[test]
    fn broken_connection_is_found_in_the_error_chain() {
        #[derive(Debug, thiserror::Error)]
        #[error("outer")]
        struct Outer(#[source] std::io::Error);

        let reset = Outer(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
        assert!(chain_has_broken_connection(&reset));
        let closed = std::io::Error::other(CONNECTION_CLOSED_TEXT);
        assert!(chain_has_broken_connection(&closed));
        let other = Outer(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(!chain_has_broken_connection(&other));
    }
}
