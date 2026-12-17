//! HTTP downloads (`downloads.py`): tools, models and the Steam profile page.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// GET `url` into memory.
pub fn get_bytes(url: &str, timeout: Duration) -> Result<Vec<u8>> {
    let mut response = agent(timeout)
        .get(url)
        .call()
        .map_err(|e| http_error(url, e))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .with_config()
        .limit(1024 * 1024 * 1024)
        .reader()
        .read_to_end(&mut bytes)?;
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

/// Download `url` to `dest` (written as `.part` first, renamed when complete).
///
/// `task.progress(percent, "<label>: <done>/<total> MB")` is called at most every 5 %.
pub fn download_file(
    url: &str,
    dest: &Path,
    label: &str,
    task: &Task,
    timeout: Duration,
) -> Result<PathBuf> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = dest.with_file_name(format!("{}.part", crate::workspace::name_of(dest)));
    let mut response = agent(timeout)
        .get(url)
        .call()
        .map_err(|e| http_error(url, e))?;
    let total = response.body().content_length().unwrap_or(0);
    let mut reader = response.body_mut().with_config().limit(u64::MAX).reader();
    let mut file = std::fs::File::create(&partial)?;
    let mut buffer = vec![0u8; 256 * 1024];
    let (mut done, mut last_step) = (0u64, -1i64);
    let result = (|| -> Result<()> {
        loop {
            task.check()?;
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])?;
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
        Ok(())
    })();
    drop(file);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    std::fs::rename(&partial, dest)?;
    log::info!(
        "Descargado {} ({:.1} MB)",
        crate::workspace::name_of(dest),
        crate::mb(crate::file_size(dest))
    );
    Ok(dest.to_path_buf())
}

/// Extract the first member of a ZIP archive whose name ends with `suffix`
/// (case-insensitive) to `dest`. `Ok(false)` when there is none.
pub fn extract_zip_member(zip_bytes: &[u8], suffix: &str, dest: &Path) -> Result<bool> {
    let suffix = suffix.to_lowercase();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))
        .map_err(|e| Error::msg(e.to_string()))?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| Error::msg(e.to_string()))?;
        let matches = file
            .name()
            .map(|n| n.to_lowercase().ends_with(&suffix))
            .unwrap_or(false);
        if matches && file.is_file() {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = std::fs::File::create(dest)?;
            std::io::copy(&mut file, &mut out)?;
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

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
        let result = download_file(&url, &dest, "Modelos", &task, Duration::from_secs(10));
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(!dest.exists());
        assert!(!dir.path().join("models.zip.part").exists());
    }
}
