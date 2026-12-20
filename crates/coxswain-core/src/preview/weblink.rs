//! A web link from a preview made safe to show and open: the one rule both apps follow
//! (`webLink` in `gui/src/blocks.js` is its twin for the desktop app's page).

/// The longest address that may open, counted after percent-encoding.
pub const LONGEST_LINK: usize = 2048;

/// A link as it is shown and as it opens.
#[derive(Debug, PartialEq, Eq)]
pub struct WebLink {
    /// The whole address, every byte that is not printable ASCII percent-encoded.
    pub href: String,
    /// The host in ASCII (punycode), for a line of its own.
    pub host: String,
}

/// Whether a link is meant for the browser (`http:` or `https:`, in any case).
pub fn is_web(link: &str) -> bool {
    let l = link.as_bytes();
    let head = |s: &str| l.len() >= s.len() && l[..s.len()].eq_ignore_ascii_case(s.as_bytes());
    head("https:") || head("http:")
}

/// The link made safe, or `None` when it must not open: not http(s), a user name or password
/// before the host, no host or one over 253 characters (labels over 63), an address over 2 KiB.
pub fn web_link(link: &str) -> Option<WebLink> {
    let u = url::Url::parse(link).ok()?;
    if !matches!(u.scheme(), "http" | "https") || !u.username().is_empty() || u.password().is_some()
    {
        return None;
    }
    let host = u.host_str()?;
    if host.is_empty()
        || host.len() > 253
        || !host.bytes().all(|b| b.is_ascii_graphic())
        || host.split('.').any(|p| p.len() > 63)
    {
        return None;
    }
    let href: String = u
        .as_str()
        .bytes()
        .map(|b| {
            if b.is_ascii_graphic() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    (href.len() <= LONGEST_LINK).then(|| WebLink {
        href,
        host: host.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_link_shows_its_ascii_host_and_opens_just_what_is_shown() {
        let w = web_link("https://example.org/a?b#c").unwrap();
        assert_eq!(
            (w.href.as_str(), w.host.as_str()),
            ("https://example.org/a?b#c", "example.org")
        );
        assert_eq!(
            web_link("https://аpple.com/").unwrap().host,
            "xn--pple-43d.com"
        );
        assert_eq!(
            web_link("HTTPS://Example.org/").unwrap().href,
            "https://example.org/"
        );
        assert_eq!(
            web_link("https://example.org/\u{202e}gnp.exe\u{200b} x")
                .unwrap()
                .href,
            "https://example.org/%E2%80%AEgnp.exe%E2%80%8B%20x"
        );
        assert!(web_link("https://exa\u{202e}mple.org/").is_none());
        assert!(web_link("https://bank.example@evil.example/").is_none());
        assert!(web_link("https://bank.example:pw@evil.example/").is_none());
        for l in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ftp://example.org/",
            "#x",
            "https://a b",
            "https://",
            "not a url",
            "mailto:a@b.org",
        ] {
            assert!(web_link(l).is_none(), "{l}");
        }
        let long = format!(
            "https://{}.{}.{}.{}.{}.example/",
            "a".repeat(60),
            "b".repeat(60),
            "c".repeat(60),
            "d".repeat(60),
            "e".repeat(60)
        );
        assert!(web_link(&long).is_none(), "a host over 253");
        assert!(
            web_link(&format!("https://{}.example/", "a".repeat(64))).is_none(),
            "a label over 63"
        );
        assert!(web_link(&format!("https://example.org/{}", "x".repeat(3000))).is_none());
        assert!(web_link(&format!("https://example.org/{}", "x".repeat(2000))).is_some());
        assert!(
            is_web("HtTp://x") && is_web("https:x") && !is_web("ftp://x") && !is_web("mailto:x")
        );
    }
}
