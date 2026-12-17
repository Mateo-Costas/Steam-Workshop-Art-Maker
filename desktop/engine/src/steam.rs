//! Steam Community helpers: public profile lookup (`fragment_preview._ProfileFetcher`,
//! `ui/logic/upload.validate_steam_profile`) and the upload order and modes of
//! `steam_uploader.py` / `upload_tool.py`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;

/// Browser-like headers: Steam answers the XML endpoint with HTML to bare clients.
pub const BROWSER_HEADERS: &[(&str, &str)] = &[
    (
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
    ),
    ("Accept-Language", "en-US,en;q=0.9"),
];

/// Showcases need a Steam level of at least this.
pub const SHOWCASE_MIN_LEVEL: u32 = 10;

/// The only host profiles are fetched from.
pub const PROFILE_HOST: &str = "steamcommunity.com";
/// Hosts Steam serves avatars from (subdomains included).
const AVATAR_HOSTS: &[&str] = &["steamstatic.com", "akamaihd.net", "steamcommunity.com"];

const MAX_XML_BYTES: u64 = 1024 * 1024;
const MAX_HTML_BYTES: u64 = 4 * 1024 * 1024;
const MAX_AVATAR_BYTES: u64 = 2 * 1024 * 1024;

fn is_steamid64(text: &str) -> bool {
    text.len() == 17 && text.starts_with("7656") && text.bytes().all(|b| b.is_ascii_digit())
}

fn is_vanity(text: &str) -> bool {
    (2..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `(scheme, host, path)` of an absolute URL, both names lower-cased, as
/// `urllib.parse.urlsplit` reads them (tabs and line breaks are dropped).
fn split_url(link: &str) -> Option<(String, String, String)> {
    let link: String = link
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let (scheme, rest) = link.split_once(':')?;
    let rest = rest.strip_prefix("//")?;
    let (netloc, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let path = tail.split(['?', '#']).next().unwrap_or("");
    let host = netloc.rsplit_once('@').map_or(netloc, |(_, host)| host);
    let host = host.split(':').next().unwrap_or("");
    Some((
        scheme.to_ascii_lowercase(),
        host.to_lowercase(),
        path.to_string(),
    ))
}

/// `%XX` escapes decoded (`urllib.parse.unquote`: invalid escapes stay as they are).
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escape = bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit();
        if escape {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap_or(b'%'));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Canonical `https://steamcommunity.com/id/<name>` or `/profiles/<id64>` URL
/// of what the user typed: a custom URL name, a 17-digit SteamID64 or a
/// profile link (with or without scheme, http or https). `None` for anything
/// else, links to other sites included: the app never fetches another host.
pub fn profile_url(raw: &str) -> Option<String> {
    let text = raw.trim();
    if is_steamid64(text) {
        return Some(format!("https://{PROFILE_HOST}/profiles/{text}"));
    }
    if is_vanity(text) {
        return Some(format!("https://{PROFILE_HOST}/id/{text}"));
    }
    let link = if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    };
    let (scheme, host, path) = split_url(&link)?;
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let steam = host == PROFILE_HOST || host == format!("www.{PROFILE_HOST}");
    if !(matches!(scheme.as_str(), "http" | "https") && steam && parts.len() >= 2) {
        return None;
    }
    let (kind, value) = (parts[0].to_lowercase(), percent_decode(parts[1]));
    match kind.as_str() {
        "profiles" if is_steamid64(&value) => {
            Some(format!("https://{PROFILE_HOST}/profiles/{value}"))
        }
        "id" if is_vanity(&value) => Some(format!("https://{PROFILE_HOST}/id/{value}")),
        _ => None,
    }
}

/// An avatar is only downloaded over https from Steam's image hosts.
fn is_avatar_url(url: &str) -> bool {
    split_url(url).is_some_and(|(scheme, host, _)| {
        scheme == "https"
            && AVATAR_HOSTS
                .iter()
                .any(|h| host == *h || host.ends_with(&format!(".{h}")))
    })
}

/// MIME type of an avatar picture that decodes as JPEG, PNG, GIF or WEBP.
fn avatar_mime(bytes: &[u8]) -> Option<&'static str> {
    use image::ImageFormat;
    let format = image::guess_format(bytes).ok()?;
    let mime = match format {
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Png => "image/png",
        ImageFormat::Gif => "image/gif",
        ImageFormat::WebP => "image/webp",
        _ => return None,
    };
    image::load_from_memory_with_format(bytes, format).ok()?;
    Some(mime)
}

/// GET a Steam page as text, refusing answers over `limit` bytes.
fn read_text(url: &str, limit: u64, timeout: Duration) -> crate::Result<String> {
    let bytes = crate::net::get_bytes(url, BROWSER_HEADERS, limit, timeout)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// URL of the public XML view of a profile.
pub fn profile_xml_url(profile_url: &str) -> String {
    let base = profile_url.trim_end_matches('/');
    if base.contains("?xml=1") {
        base.to_string()
    } else {
        format!("{base}/?xml=1")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub avatar_url: String,
    pub online: bool,
}

/// Why a profile lookup failed; the UI turns each case into its translated text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    /// `steam_unreachable`: network error.
    Unreachable(String),
    /// `steam_bad_answer`: not the XML document (private profile, rate limit...).
    BadAnswer,
    /// `profile_unavailable`: Steam answered with an `<error>`.
    Unavailable(String),
}

/// Text of the first `<tag>`, with CDATA unwrapped and XML entities decoded.
fn xml_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&close)?;
    let inner = xml[start..end].trim();
    let text = match inner
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        Some(cdata) => cdata.to_string(),
        None => inner
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    };
    Some(text)
}

/// Parse the answer of the `?xml=1` endpoint.
pub fn parse_profile_xml(xml: &str) -> Result<Profile, ProfileError> {
    let body = xml.trim_start_matches('\u{feff}').trim_start();
    let root = ["<profile>", "<response>", "<profile ", "<response "]
        .iter()
        .any(|tag| body.contains(tag));
    if !(body.starts_with('<') && root)
        || body.starts_with("<!DOCTYPE html")
        || body.starts_with("<html")
    {
        return Err(ProfileError::BadAnswer);
    }
    if let Some(error) = xml_text(body, "error").filter(|e| !e.is_empty()) {
        return Err(ProfileError::Unavailable(error));
    }
    let name = xml_text(body, "steamID")
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "SteamUser".into());
    let avatar_url = xml_text(body, "avatarFull")
        .filter(|u| !u.is_empty())
        .or_else(|| xml_text(body, "avatarMedium"))
        .unwrap_or_default();
    let state = xml_text(body, "onlineState")
        .unwrap_or_default()
        .to_lowercase();
    Ok(Profile {
        name,
        avatar_url,
        online: state == "online" || state == "in-game",
    })
}

/// Fetch name, avatar URL and online state of a public profile.
pub fn fetch_profile(profile_url: &str) -> Result<Profile, ProfileError> {
    let xml = read_text(
        &profile_xml_url(profile_url),
        MAX_XML_BYTES,
        Duration::from_secs(12),
    )
    .map_err(|e| ProfileError::Unreachable(e.to_string()))?;
    parse_profile_xml(&xml)
}

/// Steam level shown on the profile page, if the page shows it.
pub fn parse_level(html: &str) -> Option<u32> {
    static LEVEL: OnceLock<Regex> = OnceLock::new();
    LEVEL
        .get_or_init(|| Regex::new(r#"friendPlayerLevelNum">\s*(\d+)"#).unwrap())
        .captures(html)
        .and_then(|c| c[1].parse().ok())
}

/// Level of a profile (None when the page cannot be read).
pub fn fetch_level(url: &str) -> Option<u32> {
    read_text(&profile_url(url)?, MAX_HTML_BYTES, Duration::from_secs(12))
        .ok()
        .and_then(|html| parse_level(&html))
}

/// Avatar picture and its MIME type (optional decoration: errors are None).
pub fn fetch_avatar(url: &str) -> Option<(Vec<u8>, &'static str)> {
    if !is_avatar_url(url) {
        return None;
    }
    let bytes = crate::net::get_bytes(
        url,
        BROWSER_HEADERS,
        MAX_AVATAR_BYTES,
        Duration::from_secs(10),
    )
    .ok()?;
    let mime = avatar_mime(&bytes)?;
    Some((bytes, mime))
}

// ---------------------------------------------------------------------------
// Upload order and modes
// ---------------------------------------------------------------------------

/// Part number of a fragment: `_part_N` / `_partN` / `_part-N`, else the trailing number.
pub fn parse_part_number(path: &Path) -> Option<u64> {
    static PART: OnceLock<Regex> = OnceLock::new();
    static TRAILING: OnceLock<Regex> = OnceLock::new();
    let name = crate::workspace::name_of(path);
    let part = PART.get_or_init(|| Regex::new(r"_[pP][aA][rR][tT][_\-]?(\d+)").unwrap());
    if let Some(n) = part.captures(&name).and_then(|c| c[1].parse().ok()) {
        return Some(n);
    }
    // `(\d+)(?=\.[^.]+$)`: digits right before the last extension.
    let trailing = TRAILING.get_or_init(|| Regex::new(r"(\d+)\.[^.]+$").unwrap());
    trailing.captures(&name).and_then(|c| c[1].parse().ok())
}

/// Upload order: by part number, files without one last, "main" before "side".
pub fn sort_by_part(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut sorted = files.to_vec();
    sorted.sort_by_cached_key(|path| {
        let number = parse_part_number(path);
        let name = crate::workspace::name_of(path).to_lowercase();
        (
            number.is_none(),
            number.unwrap_or(0),
            name.contains("side"),
            name,
        )
    });
    sorted
}

/// How Steam must classify an upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UploadMode {
    Artwork,
    Screenshot,
    Workshop,
}

/// One entry of the Upload Tool's preset list (`upload_tool.UPLOAD_PRESETS`).
#[derive(Debug, Clone, serde::Serialize)]
pub struct UploadPreset {
    pub key: &'static str,
    pub mode: UploadMode,
    pub auto_spoof: bool,
    pub label: &'static str,
}

pub const UPLOAD_PRESETS: &[UploadPreset] = &[
    UploadPreset {
        key: "workshop_5part",
        mode: UploadMode::Workshop,
        auto_spoof: false,
        label: "Workshop Showcase 5 partes (638x354)",
    },
    UploadPreset {
        key: "featured_630",
        mode: UploadMode::Artwork,
        auto_spoof: false,
        label: "Featured Artwork 630×H (1 slot)",
    },
    UploadPreset {
        key: "artwork_single_630",
        mode: UploadMode::Artwork,
        auto_spoof: false,
        label: "Artwork single 630×354 (sin side image, 16:9)",
    },
    UploadPreset {
        key: "artwork_2part",
        mode: UploadMode::Artwork,
        auto_spoof: false,
        label: "Artwork 506+100 (main+side, alto libre)",
    },
    UploadPreset {
        key: "artwork_4grid",
        mode: UploadMode::Artwork,
        auto_spoof: false,
        label: "Artwork 4-grid 4×245",
    },
    UploadPreset {
        key: "panorama_5_630",
        mode: UploadMode::Artwork,
        auto_spoof: true,
        label: "Panorama artwork 5×630×360",
    },
    UploadPreset {
        key: "screenshot_638",
        mode: UploadMode::Screenshot,
        auto_spoof: false,
        label: "Screenshot Showcase 638×354 (1 slot)",
    },
    UploadPreset {
        key: "screenshot_4grid",
        mode: UploadMode::Screenshot,
        auto_spoof: false,
        label: "Screenshot 4-grid 4×638×354",
    },
    UploadPreset {
        key: "workshop_5slot_150",
        mode: UploadMode::Workshop,
        auto_spoof: false,
        label: "Workshop 5×150×150",
    },
    UploadPreset {
        key: "workshop_5slot_119",
        mode: UploadMode::Workshop,
        auto_spoof: false,
        label: "Workshop 5×119×119 (nativo)",
    },
    UploadPreset {
        key: "manual_artwork",
        mode: UploadMode::Artwork,
        auto_spoof: false,
        label: "— Manual: Artwork (file_type=3)",
    },
    UploadPreset {
        key: "manual_screenshot",
        mode: UploadMode::Screenshot,
        auto_spoof: true,
        label: "— Manual: Screenshot (file_type=5)",
    },
    UploadPreset {
        key: "manual_workshop",
        mode: UploadMode::Workshop,
        auto_spoof: false,
        label: "— Manual: Workshop (file_type=0)",
    },
];

/// Published-file ids typed by the user ("123, 456;789"): digits only, in order.
pub fn parse_existing_ids(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_string)
        .collect()
}

/// Part shown for the `index`-th upload (from 1): the file's part number, or
/// `index` when it has none or it is 0 (`_parse_part_number(path) or i`).
pub fn upload_part(path: &Path, index: usize) -> u64 {
    parse_part_number(path)
        .filter(|&n| n != 0)
        .unwrap_or(index as u64)
}

/// Item title of one upload: "{prefix} - {part}/{total}".
pub fn upload_title(prefix: &str, path: &Path, index: usize, total: usize) -> String {
    format!("{prefix} - {}/{total}", upload_part(path, index))
}

/// Published-file id in a Steam URL (`?id=` / `&id=`, 6+ digits).
pub fn published_id(url: &str) -> Option<String> {
    static ID: OnceLock<Regex> = OnceLock::new();
    ID.get_or_init(|| Regex::new(r"[?&]id=(\d{6,})").unwrap())
        .captures(url)
        .map(|c| c[1].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_urls_are_normalised() {
        for (raw, expected) in [
            (
                "gabelogannewell",
                "https://steamcommunity.com/id/gabelogannewell",
            ),
            (
                "76561197960287930",
                "https://steamcommunity.com/profiles/76561197960287930",
            ),
            (
                "https://steamcommunity.com/id/gabe/",
                "https://steamcommunity.com/id/gabe",
            ),
            (
                "steamcommunity.com/profiles/76561197960287930/?xml=1",
                "https://steamcommunity.com/profiles/76561197960287930",
            ),
            (
                "http://www.steamcommunity.com/id/gabe",
                "https://steamcommunity.com/id/gabe",
            ),
            // 16 digits is a custom name, not a SteamID64.
            (
                "7656119796028793",
                "https://steamcommunity.com/id/7656119796028793",
            ),
            (
                " HTTPS://User@SteamCommunity.com:443/ID/ga%62e#x ",
                "https://steamcommunity.com/id/gabe",
            ),
        ] {
            assert_eq!(profile_url(raw).as_deref(), Some(expected), "{raw}");
        }
    }

    #[test]
    fn profile_urls_outside_steam_are_refused() {
        for raw in [
            "https://evil.example/id/gabe",
            "https://steamcommunity.com.evil.example/id/gabe",
            "file:///C:/Windows/win.ini",
            "https://steamcommunity.com/market/",
            "",
            "name with spaces",
            "https://steamcommunity.com/id/../../login",
            "javascript:alert(1)",
            "steamcommunity.com/id/x?next=https://evil.example",
            "https://evil.example@steamcommunity.com.evil.example/id/gabe",
            "ftp://steamcommunity.com/id/gabe",
            "https://steamcommunity.com/id/%2e%2e",
        ] {
            assert_eq!(profile_url(raw), None, "{raw}");
        }
    }

    #[test]
    fn avatars_only_come_from_steam_https() {
        assert!(is_avatar_url(
            "https://avatars.steamstatic.com/abc_full.jpg"
        ));
        assert!(is_avatar_url(
            "https://avatars.fastly.steamstatic.com/abc_full.jpg"
        ));
        assert!(!is_avatar_url(
            "http://avatars.steamstatic.com/abc_full.jpg"
        ));
        assert!(!is_avatar_url(
            "https://avatars.steamstatic.com.evil.example/a.jpg"
        ));
        assert!(!is_avatar_url("https://evil.example/steamstatic.com.jpg"));
        assert!(!is_avatar_url(""));
    }

    #[test]
    fn avatar_decoding_is_limited_to_web_formats() {
        let mut png = Vec::new();
        image::RgbImage::new(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(avatar_mime(&png), Some("image/png"));
        let mut bmp = Vec::new();
        image::RgbImage::new(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .unwrap();
        assert_eq!(avatar_mime(&bmp), None, "BMP is not a web format");
        assert_eq!(avatar_mime(b"II*\0 a TIFF header"), None);
        assert_eq!(
            avatar_mime(&png[..png.len() / 2]),
            None,
            "a cut picture is refused"
        );
    }

    #[test]
    fn profile_xml_urls() {
        assert_eq!(
            profile_xml_url("https://steamcommunity.com/id/a/"),
            "https://steamcommunity.com/id/a/?xml=1"
        );
        assert_eq!(
            profile_xml_url("https://s/id/a/?xml=1"),
            "https://s/id/a/?xml=1"
        );
    }

    #[test]
    fn parses_the_profile_xml() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><profile><steamID64>1</steamID64>\
                   <steamID><![CDATA[Mi Nombre & Co]]></steamID><onlineState>in-game</onlineState>\
                   <avatarMedium><![CDATA[https://a/m.jpg]]></avatarMedium><avatarFull><![CDATA[https://a/f.jpg]]></avatarFull></profile>";
        let profile = parse_profile_xml(xml).unwrap();
        assert_eq!(profile.name, "Mi Nombre & Co");
        assert_eq!(profile.avatar_url, "https://a/f.jpg");
        assert!(profile.online);
        let error = "<?xml version=\"1.0\"?><response><error><![CDATA[The specified profile could not be found.]]></error></response>";
        assert_eq!(
            parse_profile_xml(error),
            Err(ProfileError::Unavailable(
                "The specified profile could not be found.".into()
            ))
        );
        assert_eq!(
            parse_profile_xml("<!DOCTYPE html><html></html>"),
            Err(ProfileError::BadAnswer)
        );
        let bare = "<profile><steamID></steamID><onlineState>offline</onlineState></profile>";
        assert_eq!(
            parse_profile_xml(bare).unwrap(),
            Profile {
                name: "SteamUser".into(),
                avatar_url: String::new(),
                online: false
            }
        );
    }

    #[test]
    fn reads_the_level() {
        assert_eq!(
            parse_level(r#"<span class="friendPlayerLevelNum">  42</span>"#),
            Some(42)
        );
        assert_eq!(parse_level("no level"), None);
    }

    #[test]
    fn sorts_fragments_like_the_uploader() {
        let names = [
            "b_side_part_2.gif",
            "x.gif",
            "a_part_10.gif",
            "b_part_2.gif",
            "c_part1.gif",
            "frame3.png",
        ];
        let files: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
        let sorted: Vec<String> = sort_by_part(&files)
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        assert_eq!(
            sorted,
            [
                "c_part1.gif",
                "b_part_2.gif",
                "b_side_part_2.gif",
                "frame3.png",
                "a_part_10.gif",
                "x.gif"
            ]
        );
        assert_eq!(parse_part_number(Path::new("A_PART-7.gif")), Some(7));
        assert_eq!(upload_title("Art", Path::new("q.gif"), 3, 5), "Art - 3/5");
        assert_eq!(
            upload_title("Art", Path::new("q_part_4.gif"), 1, 5),
            "Art - 4/5"
        );
        assert_eq!(
            upload_title("Art", Path::new("q_part_0.gif"), 2, 5),
            "Art - 2/5"
        );
    }

    #[test]
    fn parses_ids() {
        assert_eq!(parse_existing_ids(" 123, 45x;678 ;"), ["123", "678"]);
        assert_eq!(
            published_id("https://steamcommunity.com/sharedfiles/filedetails/?id=3123456789"),
            Some("3123456789".into())
        );
        assert_eq!(published_id("https://x/?id=123"), None);
        assert_eq!(UPLOAD_PRESETS.len(), 13);
    }
}
