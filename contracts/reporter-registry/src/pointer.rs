/// Only public pointers belong here. A zero length input clears a pointer.
/// No dereferencing or interpretation of the linked content happens on chain.
pub fn valid(value: &[u8]) -> bool {
    if value.is_empty() {
        return true;
    }
    let Some(destination) = value
        .strip_prefix(b"https://")
        .or_else(|| value.strip_prefix(b"ipfs://"))
    else {
        return false;
    };
    let authority = destination
        .split(|b| matches!(*b, b'/' | b'?' | b'#'))
        .next()
        .unwrap_or_default();
    !authority.is_empty()
        && !authority.contains(&b'@')
        && destination
            .iter()
            .all(|b| b.is_ascii_graphic() && *b != b'\\')
}

#[cfg(test)]
mod tests {
    use super::valid;
    #[test]
    fn accepts_links_and_clear() {
        for text in [
            "",
            "https://example.org/contact?name=a%20b",
            "ipfs://bafy123/methods",
        ] {
            assert!(valid(text.as_bytes()));
        }
    }
    #[test]
    fn rejects_credentials_empty_destinations_and_unsafe_schemes() {
        for text in [
            "http://example.org",
            "https://",
            "ipfs:///",
            "https://?a",
            "https://#top",
            "https://a:b@example.org",
            "https://a b",
            "https://a\nb",
            "https://a\\b",
            "javascript:alert(1)",
        ] {
            assert!(!valid(text.as_bytes()));
        }
    }
}
