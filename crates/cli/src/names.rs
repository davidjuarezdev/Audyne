//! The saved file's name: `Artist - Title (Version)`, made safe for Windows, macOS and Linux.
//!
//! Naming templates come later; this is the one fixed name the CLI MVP uses.

use audyne_plugin_api::TrackInfo;

/// Longest stem kept, in characters, so the full path stays well under Windows' 260.
const MAX_STEM_CHARS: usize = 180;

/// Longest stem kept, in UTF-8 bytes. Linux and macOS allow 255 bytes per file name, and
/// the name on disk also carries the extension and `.part` (`.flac.part` is 10 bytes), so
/// this leaves room for both. Windows counts UTF-16 units, which are never more than UTF-8
/// bytes, so the same cut keeps the name under its 255 too.
const MAX_STEM_BYTES: usize = 200;

/// `Artist - Title (Version)`, without an extension. The first artist listed is used.
pub fn file_stem(track: &TrackInfo) -> String {
    let artist = track
        .artists
        .first()
        .map(|a| a.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or("Unknown Artist");
    let title = match track.title.trim() {
        "" => "Unknown Title",
        title => title,
    };
    let mut stem = format!("{artist} - {title}");
    if let Some(version) = track.version.as_deref().map(str::trim)
        && !version.is_empty()
        && !names_version(title, version)
    {
        stem.push_str(&format!(" ({version})"));
    }
    safe(&stem)
}

/// Whether the title already ends in the version, as `(Live)` or `[Live]` (any case). A
/// title that only contains the word, such as `Live Forever` for version `Live`, doesn't.
fn names_version(title: &str, version: &str) -> bool {
    let title = title.to_lowercase();
    let version = version.to_lowercase();
    title.ends_with(&format!("({version})")) || title.ends_with(&format!("[{version}]"))
}

/// Replaces what a file name cannot hold on Windows (the strictest of the three) and trims
/// what Windows strips silently.
fn safe(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .take(MAX_STEM_CHARS)
        .scan(0, |bytes, c| {
            *bytes += c.len_utf8();
            (*bytes <= MAX_STEM_BYTES).then_some(c)
        })
        .collect();
    // Windows drops trailing dots and spaces, which would make two names collide.
    let kept = out.trim_end_matches(['.', ' ']).len();
    out.truncate(kept);
    let out = out.trim_start().to_string();
    if out.is_empty() {
        return "Untitled".into();
    }
    // CON, NUL, COM1 and the like name devices on Windows, with or without an extension.
    let device = out
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (device.len() == 4
            && (device.starts_with("COM") || device.starts_with("LPT"))
            && device.as_bytes()[3].is_ascii_digit());
    if reserved { format!("_{out}") } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audyne_plugin_api::Artist;

    fn track(artist: &str, title: &str, version: Option<&str>) -> TrackInfo {
        TrackInfo {
            title: title.into(),
            version: version.map(Into::into),
            artists: vec![Artist {
                id: None,
                name: artist.into(),
            }],
            ..TrackInfo::default()
        }
    }

    #[test]
    fn artist_dash_title() {
        assert_eq!(
            file_stem(&track("Daft Punk", "Get Lucky", None)),
            "Daft Punk - Get Lucky"
        );
    }

    #[test]
    fn the_version_goes_in_brackets_once() {
        assert_eq!(
            file_stem(&track(
                "Queen",
                "Bohemian Rhapsody",
                Some("Remastered 2011")
            )),
            "Queen - Bohemian Rhapsody (Remastered 2011)"
        );
        assert_eq!(
            file_stem(&track("Queen", "Bohemian Rhapsody (Live)", Some("Live"))),
            "Queen - Bohemian Rhapsody (Live)"
        );
        assert_eq!(
            file_stem(&track("Oasis", "Champagne Supernova [live]", Some("Live"))),
            "Oasis - Champagne Supernova [live]"
        );
        assert_eq!(file_stem(&track("A", "B", Some("  "))), "A - B");
    }

    #[test]
    fn a_title_that_only_contains_the_version_word_still_gets_it() {
        // Otherwise the live track and the studio one would get the same name, and saving
        // the second would replace the first.
        assert_eq!(
            file_stem(&track("Oasis", "Live Forever", Some("Live"))),
            "Oasis - Live Forever (Live)"
        );
    }

    #[test]
    fn characters_windows_refuses_are_replaced() {
        assert_eq!(
            file_stem(&track("AC/DC", "What? <Who> \"Me\": A|B*C\\D", None)),
            "AC_DC - What_ _Who_ _Me__ A_B_C_D"
        );
        assert_eq!(file_stem(&track("A", "Tab\there", None)), "A - Tab_here");
    }

    #[test]
    fn trailing_dots_and_spaces_are_dropped() {
        assert_eq!(
            file_stem(&track("R.E.M.", "Losing My Religion...", None)),
            "R.E.M. - Losing My Religion"
        );
    }

    #[test]
    fn missing_names_get_placeholders() {
        let mut nameless = track("", "", None);
        assert_eq!(file_stem(&nameless), "Unknown Artist - Unknown Title");
        nameless.artists.clear();
        assert_eq!(file_stem(&nameless), "Unknown Artist - Unknown Title");
    }

    #[test]
    fn device_names_are_not_used_bare() {
        assert_eq!(safe("CON"), "_CON");
        assert_eq!(safe("com1.backup"), "_com1.backup");
        assert_eq!(safe("Console"), "Console");
    }

    #[test]
    fn long_names_are_cut() {
        let stem = file_stem(&track("A", &"e".repeat(500), None));
        assert_eq!(stem.chars().count(), MAX_STEM_CHARS);
    }

    #[test]
    fn long_non_ascii_names_are_cut_to_fit_the_file_system() {
        let dir = tempfile::tempdir().unwrap();
        // 2, 3 and 4 bytes per character in UTF-8; the last is 2 UTF-16 units too.
        for title in ["é".repeat(500), "日".repeat(500), "🎵".repeat(500)] {
            let stem = file_stem(&track("A", &title, None));
            assert!(stem.len() <= MAX_STEM_BYTES, "{} bytes", stem.len());
            assert!(
                stem.len() > MAX_STEM_BYTES - 4,
                "cut too short: {} bytes",
                stem.len()
            );
            assert!(stem.encode_utf16().count() <= 255);
            // The longest name the sink makes from it still fits on this file system.
            std::fs::write(dir.path().join(format!("{stem}.flac.part")), b"").unwrap();
        }
    }
}
