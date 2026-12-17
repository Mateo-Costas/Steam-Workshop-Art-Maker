//! Telling the user when a newer WorkshopArt release is published (`updates.py`).
//!
//! One anonymous request to the GitHub Releases API a few seconds after the
//! window opens (at most once a day, see the `updates` section of
//! config.json, which also turns the check off). Nothing is downloaded or
//! installed: the header shows a button that opens the release page.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};

use crate::{net, Config};

pub const REPO: &str = "Mateo-Costas/Steam-Workshop-Art-Maker";
const RELEASES_API: &str =
    "https://api.github.com/repos/Mateo-Costas/Steam-Workshop-Art-Maker/releases/latest";
pub const RELEASES_PAGE: &str =
    "https://github.com/Mateo-Costas/Steam-Workshop-Art-Maker/releases/latest";
/// Pages of the repository: the only addresses the button may open.
const REPO_PREFIX: &str = "https://github.com/Mateo-Costas/Steam-Workshop-Art-Maker/";

/// Seconds between two checks.
pub const CHECK_INTERVAL_S: f64 = 24.0 * 3600.0;

/// The API answers a few tens of KB; anything past this is refused.
const MAX_ANSWER_BYTES: u64 = 1 << 20;

/// A release worth announcing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Release {
    pub version: String,
    pub url: String,
}

/// `[2, 10]` from "v2.10", "WorkshopArt 2.10" or "2.10.0" (trailing zeros
/// dropped); empty when the text holds no number.
pub fn parse_version(text: &str) -> Vec<u64> {
    let bytes = text.as_bytes();
    let Some(start) = bytes.iter().position(u8::is_ascii_digit) else {
        return Vec::new();
    };
    let digits_from = |i: usize| bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut end = start + digits_from(start);
    // ".N" continues the version only when a digit follows the dot.
    while end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit() {
        end += 1 + digits_from(end + 1);
    }
    let mut parts: Vec<u64> = text[start..end]
        .split('.')
        .map(|part| part.parse().unwrap_or(u64::MAX))
        .collect();
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    parts
}

/// True when version `candidate` is strictly newer than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let new = parse_version(candidate);
    !new.is_empty() && new > parse_version(current)
}

/// Python's truth value of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `str(value)` for the strings and numbers a release entry holds; "" otherwise.
fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// An address of the repository, or the releases page.
fn safe_url(url: &str) -> String {
    if url.starts_with(REPO_PREFIX) {
        url.to_string()
    } else {
        RELEASES_PAGE.to_string()
    }
}

/// The release described by an answer of the Releases API, if it is a
/// published (not draft, not pre-release) version.
pub fn release_from(data: &Value) -> Option<Release> {
    if !data.is_object() || data.get("draft").is_some_and(truthy) {
        return None;
    }
    if data.get("prerelease").is_some_and(truthy) {
        return None;
    }
    let tag = text_of(data.get("tag_name"));
    if parse_version(&tag).is_empty() {
        return None;
    }
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        url: safe_url(&text_of(data.get("html_url"))),
    })
}

/// The latest published release, or `None` (offline, rate limit...).
pub fn latest_release(timeout: Duration) -> Option<Release> {
    let headers = [("Accept", "application/vnd.github+json")];
    let answer =
        net::get_bytes(RELEASES_API, &headers, MAX_ANSWER_BYTES, timeout).and_then(|bytes| {
            serde_json::from_slice::<Value>(&bytes).map_err(|e| crate::Error::msg(e.to_string()))
        });
    match answer {
        Ok(data) => release_from(&data),
        Err(e) => {
            log::info!("No se pudo comprobar si hay actualizaciones: {e}");
            None
        }
    }
}

fn now_s() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// The newer release to announce, or `None`.
///
/// Honours config `updates.check` (off = never) and asks `fetch` at most once
/// per [`CHECK_INTERVAL_S`] unless `force`; the last answer is kept in the
/// config so the button keeps showing between checks.
pub fn check_for_update(
    config: &Config,
    current_version: &str,
    force: bool,
    fetch: impl FnOnce() -> Option<Release>,
) -> Option<Release> {
    if !config.get("updates.check").is_none_or(|v| truthy(&v)) {
        return None;
    }
    let now = now_s();
    let last = match config.get("updates.last_check") {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    };
    if force || now - last >= CHECK_INTERVAL_S {
        if let Some(release) = fetch() {
            config.set("updates.latest", json!(release));
        }
        config.set("updates.last_check", json!(now));
    }
    let cached = config.get("updates.latest").unwrap_or(Value::Null);
    let version = text_of(cached.get("version"));
    if version.is_empty() || !is_newer(&version, current_version) {
        return None;
    }
    let url = text_of(cached.get("url"));
    Some(Release {
        version,
        url: safe_url(&url),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn versions_parse_like_python() {
        assert_eq!(parse_version("v2.10"), [2, 10]);
        assert_eq!(parse_version("WorkshopArt 2.10"), [2, 10]);
        assert_eq!(parse_version("2.10.0"), [2, 10]);
        assert_eq!(parse_version("3.0.0"), [3]);
        assert_eq!(parse_version("v0"), [0]);
        assert_eq!(parse_version("v2."), [2]);
        assert_eq!(parse_version("2.x.1"), [2]);
        assert!(parse_version("latest").is_empty());
        assert!(parse_version("").is_empty());
    }

    #[test]
    fn only_a_strictly_newer_version_counts() {
        assert!(is_newer("3.0", "2.2"));
        assert!(is_newer("2.10", "2.9"));
        assert!(is_newer("v2.2.1", "2.2"));
        assert!(!is_newer("3.0.0", "3.0"));
        assert!(!is_newer("2.1", "2.2"));
        assert!(!is_newer("beta", "2.2"));
    }

    #[test]
    fn drafts_prereleases_and_foreign_links_are_not_announced() {
        let page = "https://github.com/Mateo-Costas/Steam-Workshop-Art-Maker/releases/tag/v3.0";
        let good = json!({"tag_name": "v3.0", "html_url": page});
        assert_eq!(
            release_from(&good),
            Some(Release {
                version: "3.0".into(),
                url: page.into()
            })
        );
        let mut draft = good.clone();
        draft["draft"] = json!(true);
        assert_eq!(release_from(&draft), None);
        let mut pre = good.clone();
        pre["prerelease"] = json!(true);
        assert_eq!(release_from(&pre), None);
        let elsewhere = json!({"tag_name": "v3.0", "html_url": "https://evil.example/x"});
        assert_eq!(release_from(&elsewhere).unwrap().url, RELEASES_PAGE);
        assert_eq!(release_from(&json!({"tag_name": "latest"})), None);
        assert_eq!(release_from(&json!([1, 2])), None);
    }

    fn config_in(dir: &tempfile::TempDir) -> Config {
        Config::load(&dir.path().join("config.json"))
    }

    fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            url: format!("{REPO_PREFIX}releases/tag/v{version}"),
        }
    }

    #[test]
    fn checks_once_a_day_and_keeps_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(&dir);
        let calls = Cell::new(0);
        let fetch = || {
            calls.set(calls.get() + 1);
            Some(release("3.0"))
        };
        assert_eq!(
            check_for_update(&config, "2.2", false, fetch),
            Some(release("3.0"))
        );
        // Within the day: no request, the kept answer still shows the button.
        assert_eq!(
            check_for_update(&config, "2.2", false, fetch),
            Some(release("3.0"))
        );
        assert_eq!(calls.get(), 1);
        // Once updated, the same answer is no longer news.
        assert_eq!(check_for_update(&config, "3.0", false, fetch), None);
        // force asks again.
        check_for_update(&config, "3.0", true, fetch);
        assert_eq!(calls.get(), 2);
        // Kept in config.json for the next launch.
        let saved = config_in(&dir);
        assert_eq!(saved.get("updates.latest.version"), Some(json!("3.0")));
    }

    #[test]
    fn a_failed_check_keeps_the_previous_answer() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(&dir);
        check_for_update(&config, "2.2", true, || Some(release("3.0")));
        assert_eq!(
            check_for_update(&config, "2.2", true, || None),
            Some(release("3.0"))
        );
    }

    #[test]
    fn turned_off_means_no_request() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(&dir);
        config.set("updates.check", json!(false));
        let asked = Cell::new(false);
        let result = check_for_update(&config, "2.2", true, || {
            asked.set(true);
            Some(release("3.0"))
        });
        assert_eq!(result, None);
        assert!(!asked.get());
    }

    #[test]
    fn a_hand_edited_link_never_leaves_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(&dir);
        config.set("updates.last_check", json!(now_s()));
        config.set(
            "updates.latest",
            json!({"version": "9.0", "url": "https://evil.example/setup.exe"}),
        );
        let found = check_for_update(&config, "2.2", false, || None).unwrap();
        assert_eq!(found.url, RELEASES_PAGE);
    }
}
