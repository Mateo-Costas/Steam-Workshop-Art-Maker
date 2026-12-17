//! HTTP downloads (`downloads.py`): tools, models and the Steam profile page.
//!
//! The app downloads executables and then runs them, so every archive is
//! checked before it is used: pinned releases against the SHA-256 recorded
//! when the release was added, rolling builds against the checksum their
//! publisher lists next to them. A mismatch deletes the file and fails with
//! [`Error::Integrity`].

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::{Error, Result, Task};

const USER_AGENT: &str = "WorkshopArt";

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(timeout))
        .timeout_recv_response(Some(timeout))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

fn http_error(url: &str, e: ureq::Error) -> Error {
    Error::msg(format!("{e} ({url})"))
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    host.split(':').next().unwrap_or("")
}

/// GET `url` into memory, with extra headers. Answers larger than `limit`
/// bytes are refused.
pub fn get_bytes(
    url: &str,
    headers: &[(&str, &str)],
    limit: u64,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let mut request = agent(timeout).get(url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut response = request.call().map_err(|e| http_error(url, e))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .with_config()
        .limit(u64::MAX)
        .reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Error::msg(format!(
            "respuesta demasiado grande de {}",
            host_of(url)
        )));
    }
    Ok(bytes)
}

/// GET `url` as text, with extra headers.
pub fn get_text(url: &str, headers: &[(&str, &str)], timeout: Duration) -> Result<String> {
    let mut request = agent(timeout).get(url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut response = request.call().map_err(|e| http_error(url, e))?;
    response
        .body_mut()
        .read_to_string()
        .map_err(|e| http_error(url, e))
}

/// Lower-case hex digest; accepts the `sha256:<hex>` form GitHub uses.
pub fn normalize_sha256(value: &str) -> Result<String> {
    let value = value.trim().to_lowercase();
    let value = value.strip_prefix("sha256:").unwrap_or(&value);
    if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(value.to_string())
    } else {
        Err(Error::msg(format!("SHA-256 no válido: '{value}'")))
    }
}

/// Lower-case hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Find `filename` in a `sha256sum` output (binary-mode `*name` accepted).
pub fn parse_sha256_list(text: &str, filename: &str) -> Option<String> {
    for line in text.lines() {
        let Some((hash, name)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        if name.trim_start().trim_start_matches('*').trim() == filename {
            return normalize_sha256(hash).ok();
        }
    }
    None
}

/// SHA-256 of `filename` from a `sha256sum`-style list ("<hex>  <name>" lines).
///
/// `None` when the list cannot be fetched or does not mention the file, so
/// callers decide whether to continue unverified.
pub fn published_sha256(checksums_url: &str, filename: &str) -> Option<String> {
    match get_text(checksums_url, &[], Duration::from_secs(30)) {
        Ok(text) => parse_sha256_list(&text, filename),
        Err(e) => {
            log::warn!("No se pudo leer la lista de checksums {checksums_url}: {e}");
            None
        }
    }
}

/// Download `url` to `dest` (written as `.part` first, renamed when complete).
///
/// `task.progress(percent, "<label>: <done>/<total> MB")` is called at most
/// every 5 %. When `sha256` is given the content must match it. An incomplete
/// or mismatching file fails with [`Error::Integrity`] and a cancel with
/// [`Error::Cancelled`]; nothing is left at `dest` unless the download is
/// complete and verified.
pub fn download_file(
    url: &str,
    dest: &Path,
    label: &str,
    task: &Task,
    timeout: Duration,
    sha256: Option<&str>,
) -> Result<PathBuf> {
    let expected = sha256.map(normalize_sha256).transpose()?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = dest.with_file_name(format!("{}.part", crate::workspace::name_of(dest)));
    let outcome = fetch(url, &partial, label, task, timeout, expected.as_deref())
        .and_then(|()| std::fs::rename(&partial, dest).map_err(Error::from));
    if let Err(e) = outcome {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    log::info!(
        "Descargado {} ({:.1} MB{})",
        crate::workspace::name_of(dest),
        crate::mb(crate::file_size(dest)),
        if expected.is_some() {
            ", SHA-256 verificado"
        } else {
            ""
        }
    );
    Ok(dest.to_path_buf())
}

fn fetch(
    url: &str,
    partial: &Path,
    label: &str,
    task: &Task,
    timeout: Duration,
    expected: Option<&str>,
) -> Result<()> {
    let incomplete = |done: u64, total: u64| {
        Error::Integrity(format!(
            "{label}: descarga incompleta ({done} de {total} bytes)"
        ))
    };
    let mut response = agent(timeout)
        .get(url)
        .call()
        .map_err(|e| http_error(url, e))?;
    // ureq reports no length for a body it decompresses: only an
    // uncompressed transfer can be compared byte for byte.
    let total = response.body().content_length().unwrap_or(0);
    let mut reader = response.body_mut().with_config().limit(u64::MAX).reader();
    let mut file = std::fs::File::create(partial)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let (mut done, mut last_step) = (0u64, -1i64);
    loop {
        task.check()?;
        let read = match reader.read(&mut buffer) {
            Ok(read) => read,
            // The connection closed before Content-Length bytes arrived.
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && total > 0 => {
                return Err(incomplete(done, total))
            }
            Err(e) => return Err(e.into()),
        };
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
        digest.update(&buffer[..read]);
        done += read as u64;
        if let Some(step) = (done * 20).checked_div(total) {
            let step = step as i64; // 5 % steps
            if step != last_step {
                last_step = step;
                task.progress(
                    done as f64 * 100.0 / total as f64,
                    &format!(
                        "{label}: {:.0}/{:.0} MB",
                        done as f64 / 1_048_576.0,
                        total as f64 / 1_048_576.0
                    ),
                );
            }
        }
    }
    file.flush()?;
    if total > 0 && done != total {
        return Err(incomplete(done, total));
    }
    if expected.is_some_and(|expected| hex(&digest.finalize()) != expected) {
        return Err(Error::Integrity(format!(
            "{label}: el SHA-256 no coincide (archivo dañado o alterado)"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    /// A local server that answers one request with `payload`, announcing
    /// `length` bytes, and then closes the connection.
    fn serve(payload: Vec<u8>, length: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n"
                );
                let _ = stream.write_all(&payload);
            }
        });
        format!("http://{address}/tool.zip")
    }

    /// A local server that sends 16 MB in 64 KB pieces, 50 ms apart (13 s in all).
    fn slow_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request);
                let total = 16 * 1024 * 1024;
                let piece = vec![0u8; 64 * 1024];
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\n\r\n");
                for _ in 0..total / piece.len() {
                    if stream.write_all(&piece).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
        format!("http://{address}/models.zip")
    }

    fn entries(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_download_with_the_expected_sha256_is_kept() {
        let payload = b"tool".repeat(100_000);
        let url = serve(payload.clone(), payload.len());
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("tool.zip");
        let expected = format!("SHA256:{}", sha256_hex(&payload).to_uppercase());
        let task = Task::default();
        let result = download_file(
            &url,
            &dest,
            "tool",
            &task,
            Duration::from_secs(10),
            Some(&expected),
        );
        assert_eq!(result.unwrap(), dest);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        assert_eq!(entries(dir.path()), ["tool.zip"]);
    }

    #[test]
    fn a_tampered_download_is_refused_and_deleted() {
        let payload = b"malicious payload".to_vec();
        let url = serve(payload.clone(), payload.len());
        let dir = tempfile::tempdir().unwrap();
        let expected = sha256_hex(b"the real tool");
        let result = download_file(
            &url,
            &dir.path().join("tool.zip"),
            "tool",
            &Task::default(),
            Duration::from_secs(10),
            Some(&expected),
        );
        match result {
            Err(Error::Integrity(text)) => {
                assert_eq!(
                    text,
                    "tool: el SHA-256 no coincide (archivo dañado o alterado)"
                )
            }
            other => panic!("{other:?}"),
        }
        assert!(entries(dir.path()).is_empty(), "nothing may be left behind");
    }

    #[test]
    fn a_truncated_download_is_refused_and_deleted() {
        let url = serve(b"half".to_vec(), 8);
        let dir = tempfile::tempdir().unwrap();
        let result = download_file(
            &url,
            &dir.path().join("tool.zip"),
            "tool",
            &Task::default(),
            Duration::from_secs(10),
            None,
        );
        match result {
            Err(Error::Integrity(text)) => {
                assert_eq!(text, "tool: descarga incompleta (4 de 8 bytes)")
            }
            other => panic!("{other:?}"),
        }
        assert!(entries(dir.path()).is_empty());
    }

    #[test]
    fn an_invalid_expected_sha256_is_an_error_before_downloading() {
        let dir = tempfile::tempdir().unwrap();
        let result = download_file(
            "http://127.0.0.1:9/never.zip",
            &dir.path().join("x.zip"),
            "x",
            &Task::default(),
            Duration::from_secs(1),
            Some("1234"),
        );
        assert!(
            matches!(result, Err(Error::Msg(ref t)) if t == "SHA-256 no válido: '1234'"),
            "{result:?}"
        );
        assert!(entries(dir.path()).is_empty());
    }

    #[test]
    fn a_cancelled_download_stops_at_once_and_leaves_nothing() {
        let url = slow_server();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("models.zip");
        let task = Task::default();
        let canceller = task.clone();
        let started = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            canceller.cancel();
        });
        let result = download_file(&url, &dest, "Modelos", &task, Duration::from_secs(10), None);
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(entries(dir.path()).is_empty());
    }

    #[test]
    fn sha256_lists_are_parsed_like_sha256sum() {
        let digest = "a".repeat(64);
        let text = format!(
            "{}  ffmpeg-master-latest-win64-gpl-shared.zip\n{digest} *ffmpeg-master-latest-win64-gpl.zip\n",
            "b".repeat(64)
        );
        assert_eq!(
            parse_sha256_list(&text, "ffmpeg-master-latest-win64-gpl.zip"),
            Some(digest)
        );
        assert_eq!(parse_sha256_list(&text, "missing.zip"), None);
        assert_eq!(parse_sha256_list("nothex  file.zip", "file.zip"), None);
    }

    #[test]
    fn sha256_values_are_normalised() {
        let hex = "ab".repeat(32);
        assert_eq!(
            normalize_sha256(&format!("  sha256:{}\n", hex.to_uppercase())).unwrap(),
            hex
        );
        assert!(normalize_sha256(&"g".repeat(64)).is_err());
        assert!(normalize_sha256(&"a".repeat(63)).is_err());
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn answers_over_the_size_cap_are_refused() {
        let url = serve(vec![b'x'; 2048], 2048);
        match get_bytes(&url, &[], 1024, Duration::from_secs(10)) {
            Err(Error::Msg(text)) => assert_eq!(text, "respuesta demasiado grande de 127.0.0.1"),
            other => panic!("{other:?}"),
        }
        let url = serve(vec![b'x'; 1024], 1024);
        assert_eq!(
            get_bytes(&url, &[], 1024, Duration::from_secs(10))
                .unwrap()
                .len(),
            1024
        );
    }

    #[test]
    fn host_of_a_url() {
        assert_eq!(
            host_of("https://avatars.steamstatic.com/a.jpg"),
            "avatars.steamstatic.com"
        );
        assert_eq!(host_of("http://127.0.0.1:8080/x?y"), "127.0.0.1");
        assert_eq!(
            host_of("https://user@steamcommunity.com/id/x"),
            "steamcommunity.com"
        );
    }
}
