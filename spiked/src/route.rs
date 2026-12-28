//! Decides what an in-app web request turns into. Pure, so it can be tested on a PC.
use nxrs::alloc::{format, string::String, vec::Vec};

#[derive(Debug, PartialEq)]
pub enum Page {
    /// The public server list of a place, shown natively.
    Servers { place: i64 },
    /// The same list when the app only gave the experience (universe) id.
    ExperienceServers { universe: i64 },
    /// Anything else, shown as a QR code.
    Link { url: String },
}

const SECRETS: [&str; 7] = ["token", "ticket", "cookie", "auth", "session", "secret", "password"];

/// Drops query parameters that could sign someone else in.
fn scrub(part: &str) -> String {
    let Some((path, query)) = part.split_once('?') else { return part.into(); };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let name = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
            name != "code" && !SECRETS.iter().any(|secret| name.contains(secret))
        })
        .collect();
    if kept.is_empty() { path.into() } else { format!("{path}?{}", kept.join("&")) }
}

pub fn classify(url: &str) -> Option<Page> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(end);
    if host.is_empty() || host.contains('@') || url.bytes().any(|b| b <= b' ') {
        return None;
    }
    let (before, fragment) = match tail.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (tail, None),
    };
    if matches!(host, "roblox.com" | "www.roblox.com" | "web.roblox.com") {
        let path = before.split('?').next().unwrap_or("");
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        // The path may start with a locale: /it/games/123/name
        if let Some(at) = parts.iter().take(2).position(|part| *part == "games") {
            // The app opens /games/servers-section/<universe>, the site /games/<place>/...
            let section = parts.get(at + 1) == Some(&"servers-section");
            let id_at = at + if section { 2 } else { 1 };
            let place = parts.get(id_at).and_then(|id| id.parse::<i64>().ok()).filter(|id| *id > 0);
            let servers = section || parts[at..].contains(&"servers") || fragment.is_some_and(|f| f.contains("game-instances"));
            match (place, section, servers) {
                (Some(universe), true, _) => return Some(Page::ExperienceServers { universe }),
                (Some(place), false, true) => return Some(Page::Servers { place }),
                _ => {}
            }
        }
    }
    let mut clean = format!("https://{host}{}", scrub(before));
    // A fragment carrying key=value pairs is where OAuth puts tokens.
    if let Some(fragment) = fragment.filter(|f| !f.contains('=')) {
        clean.push('#');
        clean.push_str(fragment);
    }
    Some(Page::Link { url: clean })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(url: &str) -> Option<Page> {
        Some(Page::Link { url: url.into() })
    }

    #[test]
    fn servers_tab_is_native() {
        for url in [
            "https://www.roblox.com/games/286090429/Arsenal#!/game-instances",
            "https://www.roblox.com/it/games/286090429/Arsenal#!/game-instances",
            "https://www.roblox.com/games/286090429/servers",
        ] {
            assert_eq!(classify(url), Some(Page::Servers { place: 286090429 }), "{url}");
        }
    }

    #[test]
    fn servers_section_carries_a_universe_id() {
        assert_eq!(
            classify("https://www.roblox.com/games/servers-section/1516533665"),
            Some(Page::ExperienceServers { universe: 1516533665 })
        );
    }

    #[test]
    fn other_pages_are_links() {
        for url in ["https://www.roblox.com/my/account#!/info", "https://www.roblox.com/games/1/name"] {
            assert_eq!(classify(url), link(url));
        }
    }

    #[test]
    fn secrets_stay_off_the_code() {
        assert_eq!(classify("https://www.roblox.com/a?ticket=x&tab=2&code=y"), link("https://www.roblox.com/a?tab=2"));
        assert_eq!(classify("https://example.com/cb#access_token=x"), link("https://example.com/cb"));
    }

    #[test]
    fn rejects_bad_urls() {
        assert_eq!(classify("http://www.roblox.com/"), None);
        assert_eq!(classify("https://www.roblox.com@evil.example/"), None);
    }
}
