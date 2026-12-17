//! Recognising Qobuz links (pure, no network).

use audyne_plugin_api::{MediaKind, MediaRef};

/// Turns a Qobuz link into what it points at, or `None` if it is not one.
///
/// Understands the player links (`open.qobuz.com/track/123`, `play.qobuz.com/album/abc`)
/// and store pages (`www.qobuz.com/us-en/album/some-title/abc`, where the id is the last
/// part). Query strings, fragments and a trailing slash are ignored.
pub fn parse_url(url: &str) -> Option<MediaRef> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))?;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    if host != "qobuz.com" && !host.ends_with(".qobuz.com") {
        return None;
    }

    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    // The kind is the first part that names one; the id is the last part after it.
    let (at, kind) = parts.iter().enumerate().find_map(|(i, part)| {
        let kind = match *part {
            "track" => MediaKind::Track,
            "album" => MediaKind::Album,
            "playlist" => MediaKind::Playlist,
            "artist" | "interpreter" => MediaKind::Artist,
            _ => return None,
        };
        Some((i, kind))
    })?;
    let id = parts.get(at + 1..)?.last()?;
    let id_is_sane = id.chars().all(|c| c.is_ascii_alphanumeric());
    id_is_sane.then(|| MediaRef {
        service: "qobuz".into(),
        kind,
        id: id.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(url: &str) -> Option<(MediaKind, String)> {
        parse_url(url).map(|m| {
            assert_eq!(m.service, "qobuz");
            (m.kind, m.id)
        })
    }

    #[test]
    fn player_links() {
        assert_eq!(
            parsed("https://open.qobuz.com/track/394845155"),
            Some((MediaKind::Track, "394845155".into()))
        );
        assert_eq!(
            parsed("https://play.qobuz.com/album/k3r0yopwnd5ib"),
            Some((MediaKind::Album, "k3r0yopwnd5ib".into()))
        );
        assert_eq!(
            parsed("https://play.qobuz.com/playlist/1234/"),
            Some((MediaKind::Playlist, "1234".into()))
        );
        assert_eq!(
            parsed("http://open.qobuz.com/artist/555?si=share#top"),
            Some((MediaKind::Artist, "555".into()))
        );
    }

    #[test]
    fn store_pages_use_the_last_part_as_the_id() {
        assert_eq!(
            parsed("https://www.qobuz.com/us-en/album/some-title-artist/k3r0yopwnd5ib"),
            Some((MediaKind::Album, "k3r0yopwnd5ib".into()))
        );
        assert_eq!(
            parsed("https://www.qobuz.com/gb-en/interpreter/some-band/123456"),
            Some((MediaKind::Artist, "123456".into()))
        );
    }

    #[test]
    fn rejects_other_sites_and_malformed_links() {
        for url in [
            "https://open.spotify.com/track/394845155",
            "https://qobuz.com.evil.example/track/1",
            "https://notqobuz.com/track/1",
            "https://open.qobuz.com/track/",
            "https://open.qobuz.com/",
            "https://open.qobuz.com/genre/rock",
            "https://open.qobuz.com/track/12;drop",
            "open.qobuz.com/track/1",
            "ftp://open.qobuz.com/track/1",
            "",
        ] {
            assert_eq!(parsed(url), None, "{url}");
        }
    }
}
