//! A web or mail link from a preview made safe to show and open: the one rule both apps follow
//! (the desktop app's page asks it through the `web_link` command).

/// The longest address that may open, counted after percent-encoding.
pub const LONGEST_LINK: usize = 2048;

/// A link as it is shown and as it opens.
#[derive(Debug, PartialEq, Eq)]
pub struct WebLink {
    /// The whole address, every byte that is not printable ASCII percent-encoded.
    pub href: String,
    /// The host in ASCII (punycode), for a line of its own; for a `mailto:` link, the recipients.
    pub host: String,
}

/// Whether a link is meant for the browser or the mail program (`http:`, `https:` or `mailto:`,
/// in any case).
pub fn is_web(link: &str) -> bool {
    let l = link.as_bytes();
    let head = |s: &str| l.len() >= s.len() && l[..s.len()].eq_ignore_ascii_case(s.as_bytes());
    head("https:") || head("http:") || head("mailto:")
}

/// The link made safe, or `None` when it must not open: not http(s) or `mailto:`, a user name or
/// password before the host, no host or one over 253 characters (labels over 63), an address
/// over 2 KiB; a `mailto:` link to anything but plain addresses with at most a subject and a body.
pub fn web_link(link: &str) -> Option<WebLink> {
    let u = url::Url::parse(link).ok()?;
    let mail = u.scheme() == "mailto";
    let host = if mail {
        String::new()
    } else {
        if !matches!(u.scheme(), "http" | "https")
            || !u.username().is_empty()
            || u.password().is_some()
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
        host.to_string()
    };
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
    let host = if mail { recipients(&href)?.to_string() } else { host };
    (href.len() <= LONGEST_LINK).then_some(WebLink { href, host })
}

/// The recipients of a `mailto:` address already percent-encoded, or `None` when it asks for more
/// than plain addresses, a subject and a body: no `%2C` the mail program reads as one more
/// recipient, no query that adds recipients or attachments the host line would not show. Split at
/// the first `?` only and a second one refused, so what is checked is what the mail program reads.
fn recipients(href: &str) -> Option<&str> {
    let rest = href.get("mailto:".len()..)?;
    let (to, query) = rest.split_once('?').unwrap_or((rest, ""));
    // No `;`, `%26` or `%25` that a looser mail program reads as one more field, no NUL.
    let lower = query.to_ascii_lowercase();
    if query.contains(['?', ';', '#'])
        || lower.contains("%25")
        || lower.contains("%26")
        || lower.contains("%00")
        || href.contains('#')
        || to.len() > 253
    {
        return None;
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let plain = |s: &str, extra: &[char]| {
        !s.is_empty() && s.chars().all(|c| word(c) || extra.contains(&c))
    };
    if !to.split(',').all(|a| {
        a.split_once('@')
            .is_some_and(|(l, d)| plain(l, &['.', '+', '-']) && plain(d, &['.', '-']))
    }) {
        return None;
    }
    // A line break is a body's own, never a subject's (it would start a header of its own).
    let fine = url::form_urlencoded::parse(query.as_bytes()).all(|(k, v)| {
        k.eq_ignore_ascii_case("body")
            || (k.eq_ignore_ascii_case("subject")
                && !v.chars().any(|c| {
                    matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}' | '\u{85}' | '\u{2028}' | '\u{2029}' | '\u{fffd}')
                }))
    });
    fine.then_some(to)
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
            "mailto:",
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
            is_web("HtTp://x") && is_web("https:x") && !is_web("ftp://x") && is_web("MailTo:x")
        );
    }

    #[test]
    fn a_mail_link_shows_its_recipients_and_refuses_anything_that_adds_more() {
        let w = web_link("mailto:crew@example.org?subject=Hi").unwrap();
        assert_eq!(
            (w.href.as_str(), w.host.as_str()),
            ("mailto:crew@example.org?subject=Hi", "crew@example.org")
        );
        assert_eq!(
            web_link("mailto:a@example.org,b@example.org?Subject=x&body=y%0D%0Az")
                .unwrap()
                .host,
            "a@example.org,b@example.org"
        );
        let long = format!("mailto:a@b.org,{}@evil.org", "x".repeat(300));
        for l in [
            "mailto:gro.elpmaxe@\u{202e}bank",
            "mailto:good@bank.example?to=evil@x.org",
            "mailto:good@bank.example?cc=c@x.org",
            "mailto:good@bank.example?bcc=d@x.org",
            "mailto:good@bank.example?attach=/etc/passwd",
            "mailto:good@bank.example%2Cevil@x.org",
            "mailto:a@b.org#frag",
            "mailto:a@b.org?subject=x?cc=evil@c.org",
            "mailto:a@b.org?subject=x?&bcc=evil@c.org",
            "mailto:a@b.org?subject=x&bcc=evil@c.org",
            "mailto:a@b.org??bcc=evil@c.org",
            "mailto:a@b.org?subject=x%0D%0ABcc:%20evil@c.org",
            "mailto:a@b.org?subject=x;cc=evil@c.org",
            "mailto:a@b.org?subject=x%26cc=evil@c.org",
            "mailto:a@b.org?body=x%26attach=/etc/passwd",
            "mailto:a@b.org?subject=x%2526cc=evil@c.org",
            "mailto:a@b.org?subject=x%250Abcc:evil@c.org",
            "mailto:a@b.org?body=x%00y",
            "mailto:a@b.org?subject=x%0B%0CBcc:e@c.org",
            "mailto:a@b.org?subject=x%C2%85Bcc:e@c.org",
            "mailto:a@b.org?subject=x%E2%80%A8Bcc:e@c.org",
            "mailto:a@b.org?subject=x%C0%8ABcc:e@c.org",
            "mailto:a@b.org?subject=x#",
            "mailto:--help",
            "mailto:\\\\host\\share",
            long.as_str(),
        ] {
            assert!(web_link(l).is_none(), "{l}");
        }
    }
}
