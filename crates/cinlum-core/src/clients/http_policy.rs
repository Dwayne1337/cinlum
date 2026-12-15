use crate::error::{CinlumError, Result};
use reqwest::{Client, ClientBuilder, Response, redirect::Policy};
use url::Url;

/// Redirect policies are client-wide. Select the client by operation, since
/// Plex also uses GET for writes and some read-only queries use POST.
pub(super) fn provider_clients(builder: impl Fn() -> ClientBuilder) -> (Client, Client) {
    let reads = builder()
        .redirect(credential_redirect_policy())
        .build()
        .expect("provider read client");
    let writes = builder()
        .redirect(Policy::none())
        .build()
        .expect("provider write client");
    (reads, writes)
}

/// reqwest's error_for_status accepts 3xx. Require a direct success before
/// decoding a write response, even if a redirect has no Location.
pub(super) fn confirmed_write(response: Response) -> Result<Response> {
    let response = response.error_for_status()?;
    let status = response.status();
    if !status.is_success() {
        return Err(CinlumError::Protocol {
            message: format!("Update was not accepted ({status})."),
        });
    }
    Ok(response)
}

pub(super) fn write_rejected(status: reqwest::StatusCode) -> bool {
    status.is_client_error() && !matches!(status.as_u16(), 408 | 425 | 429)
}

/// A lost response or temporary server failure leaves the watched journal
/// pending. Keep explicit rejections distinct from reqwest transport errors.
pub(super) fn confirmed_watch_write(response: Response) -> Result<()> {
    let status = response.status();
    if write_rejected(status) {
        return Err(CinlumError::Protocol {
            message: format!("Watched change was rejected ({status})."),
        });
    }
    confirmed_write(response).map(|_| ())
}

/// Provider headers and authentication bodies must stay on the original origin.
/// Direct HTTP connections remain supported for configured LAN/VPN servers.
pub(crate) fn credential_redirect_policy() -> Policy {
    Policy::custom(|attempt| {
        if attempt.previous().len() > 10 {
            attempt.error("Too many redirects")
        } else if attempt
            .previous()
            .first()
            .is_some_and(|origin| same_http_origin(origin.as_str(), attempt.url().as_str()))
        {
            attempt.follow()
        } else {
            attempt.error("The server redirected to a different origin; use its canonical address")
        }
    })
}

pub(crate) fn same_http_origin(left: &str, right: &str) -> bool {
    let (Ok(left), Ok(right)) = (Url::parse(left), Url::parse(right)) else {
        return false;
    };
    matches!(left.scheme(), "http" | "https")
        && matches!(right.scheme(), "http" | "https")
        && left.origin() == right.origin()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_require_direct_success_including_no_content() {
        use tokio_tungstenite::tungstenite::http;
        for code in [200, 201, 204, 301, 302, 303, 307, 308] {
            let response = http::Response::builder()
                .status(code)
                .header("Location", "/done")
                .body("")
                .unwrap();
            assert_eq!(confirmed_write(response.into()).is_ok(), code < 300);
        }
    }

    #[test]
    fn origin_comparison_preserves_http_vpn_and_default_ports() {
        assert!(same_http_origin(
            "http://media.internal:80/library",
            "http://media.internal/lyrics"
        ));
        assert!(same_http_origin(
            "https://media.example:443/a",
            "https://MEDIA.example/b"
        ));
        assert!(same_http_origin(
            "http://[::1]:8096/a",
            "http://[::1]:8096/b"
        ));
    }

    #[test]
    fn origin_comparison_requires_matching_scheme_host_and_port() {
        for other in [
            "https://media.internal/a",
            "http://other.internal/a",
            "http://media.internal:8096/a",
            "file:///media.internal/a",
            "relative/path",
        ] {
            assert!(!same_http_origin("http://media.internal/a", other));
        }
    }
}
