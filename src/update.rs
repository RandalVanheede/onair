//! Looks on GitHub for a newer version when asked, and lets its installer replace this one.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const LATEST: &str = "https://api.github.com/repos/RandalVanheede/onair/releases/latest";
/// where our installers come from; anything else in the answer is not used
const FILES: &str = "https://github.com/RandalVanheede/onair/releases/download/";
/// for those without the installer
pub const PAGE: &str = "https://github.com/RandalVanheede/onair/releases/latest";
const SETUP: &str = "Onair-setup.exe";
const MOST: u64 = 1 << 30;

#[derive(Clone, PartialEq, Debug)]
struct Found {
    version: String,
    url: String,
    sum: String,
    size: u64,
}

#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<Found>>,
    /// how far the download is, in percent
    percent: Mutex<Option<u64>>,
}

/// "v1.2.3" as numbers.
fn number(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.strip_prefix('v').unwrap_or(version).split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// The installer in GitHub's answer, when it is newer than `now`.
fn newer(release: &Value, now: &str) -> Option<Found> {
    let tag = release["tag_name"].as_str()?;
    if number(tag)? <= number(now)? {
        return None;
    }
    let file = release["assets"].as_array()?.iter().find(|a| a["name"] == SETUP)?;
    let (url, sum) = (file["browser_download_url"].as_str()?, file["digest"].as_str()?.strip_prefix("sha256:")?);
    let size = file["size"].as_u64().filter(|s| (1..=MOST).contains(s))?;
    url.starts_with(FILES).then(|| Found { version: tag.trim_start_matches('v').into(), url: url.into(), sum: sum.to_lowercase(), size })
}

/// Only a copy that the installer made can be replaced by it. Others get the page to download from.
fn installed() -> bool {
    cfg!(windows) && std::env::current_exe().is_ok_and(|p| p.with_file_name("unins000.exe").is_file())
}

fn offline(e: reqwest::Error) -> String {
    eprintln!("update: {e}");
    "Can't reach GitHub, where updates come from. Check your internet connection and try again.".into()
}

fn client() -> Result<reqwest::Client, String> {
    // GitHub refuses programs without a name
    reqwest::Client::builder().user_agent(crate::APP_NAME).connect_timeout(Duration::from_secs(10)).read_timeout(Duration::from_secs(30)).build().map_err(offline)
}

/// Saves the file, and keeps it only when it is exactly what was promised.
async fn fetch(found: &Found, to: &Path, progress: impl Fn(u64)) -> Result<(), String> {
    let unsaved = |e: std::io::Error| format!("Could not save the update: {e}");
    let mut answer = client()?.get(&found.url).send().await.and_then(|r| r.error_for_status()).map_err(offline)?;
    let mut file = tokio::fs::File::create(to).await.map_err(unsaved)?;
    let (mut sum, mut got) = (Sha256::new(), 0);
    while let Some(part) = answer.chunk().await.map_err(offline)? {
        got += part.len() as u64;
        if got > found.size {
            break;
        }
        sum.update(&part);
        file.write_all(&part).await.map_err(unsaved)?;
        progress(got * 100 / found.size);
    }
    file.flush().await.map_err(unsaved)?;
    drop(file);
    let sum: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != found.size || sum != found.sum {
        let _ = tokio::fs::remove_file(to).await;
        return Err("The update was damaged on its way here. Try again.".into());
    }
    Ok(())
}

impl Updates {
    pub fn status(&self) -> Value {
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "found": self.found.lock().unwrap().as_ref().map(|f| &f.version),
            "percent": *self.percent.lock().unwrap(),
            "installed": installed(),
        })
    }

    /// Whether there is a newer version.
    pub async fn check(&self) -> Result<bool, String> {
        let answer = client()?.get(LATEST).timeout(Duration::from_secs(20)).send().await.map_err(offline)?;
        // nothing was released yet
        let found = if answer.status() == reqwest::StatusCode::NOT_FOUND {
            None
        } else {
            newer(&answer.error_for_status().map_err(offline)?.json().await.map_err(offline)?, env!("CARGO_PKG_VERSION"))
        };
        let is_new = found.is_some();
        *self.found.lock().unwrap() = found;
        Ok(is_new)
    }

    /// Gets the installer that `check` found into `dir`. One at a time.
    pub async fn download(&self, dir: &Path) -> Result<std::path::PathBuf, String> {
        let found = self.found.lock().unwrap().clone().filter(|_| installed()).ok_or("There is no update to install.")?;
        if self.percent.lock().unwrap().replace(0).is_some() {
            return Err("The update is already being downloaded.".into());
        }
        let _done = Done(&self.percent);
        let to = dir.join(SETUP);
        fetch(&found, &to, |p| *self.percent.lock().unwrap() = Some(p)).await?;
        Ok(to)
    }
}

/// Also when the page goes away halfway, which drops the download.
struct Done<'a>(&'a Mutex<Option<u64>>);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = None;
    }
}

/// Removes the installer of an earlier update. While that one is still finishing it stays until the next start.
pub fn clean_up(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(SETUP));
}

/// Starts the installer, which waits for this app to close and opens the new one.
pub fn install(setup: &Path) -> Result<(), String> {
    std::process::Command::new(setup).args(["/SILENT", "/NORESTART", "/UPDATE=1"]).spawn().map(drop).map_err(|e| format!("The update could not start: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, url: &str) -> Value {
        json!({"tag_name": tag, "assets": [
            {"name": "other.zip", "browser_download_url": "https://example.com/other.zip", "digest": "sha256:00", "size": 1},
            {"name": SETUP, "browser_download_url": url, "digest": "sha256:AB", "size": 5},
        ]})
    }

    #[test]
    fn only_a_newer_version_of_ours_is_an_update() {
        let ours = format!("{FILES}v0.10.0/{SETUP}");
        let found = newer(&release("v0.10.0", &ours), "0.9.1").unwrap();
        assert_eq!(found, Found { version: "0.10.0".into(), url: ours.clone(), sum: "ab".into(), size: 5 });
        for (tag, now) in [("v0.10.0", "0.10.0"), ("v0.10.0", "1.0.0"), ("nightly", "0.1.0"), ("v1.0", "0.1.0")] {
            assert_eq!(newer(&release(tag, &ours), now), None, "{tag} {now}");
        }
        assert_eq!(newer(&release("v0.10.0", "https://example.com/Onair-setup.exe"), "0.9.1"), None);
        assert_eq!(newer(&json!({"tag_name": "v9.0.0", "assets": []}), "0.9.1"), None);
    }

    #[tokio::test]
    async fn a_damaged_download_is_thrown_away() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let app = axum::Router::new().route("/", axum::routing::get(|| async { "hello" }));
        tokio::spawn(async move { axum::serve(listener, app).await });
        let to = std::env::temp_dir().join(format!("onair-update-{}", std::process::id()));
        let good = Found { version: "1.0.0".into(), url, sum: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824".into(), size: 5 };
        let seen = Mutex::new(0);
        fetch(&good, &to, |p| *seen.lock().unwrap() = p).await.unwrap();
        assert_eq!((std::fs::read(&to).unwrap(), *seen.lock().unwrap()), (b"hello".to_vec(), 100));
        for bad in [Found { sum: "00".into(), ..good.clone() }, Found { size: 4, ..good.clone() }, Found { size: 6, ..good.clone() }] {
            assert!(fetch(&bad, &to, |_| ()).await.is_err());
            assert!(!to.exists());
        }
    }
}
