use reqwest::redirect::Policy;
use url::Url;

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
