//! Help > Check for Updates: asks GitHub for the latest Curvexa release and
//! downloads its Windows installer. Nothing is sent but the requests
//! themselves, and only when the user asks.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

use std::io::Read;
use std::path::Path;

const LATEST: &str = "https://api.github.com/repos/kishangeo/curvexa/releases/latest";

/// The release file that installs Curvexa on this computer, where it can update itself.
pub const INSTALLER: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) { Some("Curvexa-Windows-x64-setup.exe") } else { None };

/// The latest release: its version ("0.1.2") and this computer's installer, if any.
#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub installer: Option<String>,
}

/// The release in a GitHub latest-release reply.
pub fn parse(json: &str) -> Result<Release, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let tag = v.get("tag_name").and_then(|t| t.as_str()).ok_or("unexpected reply")?;
    let installer = INSTALLER.and_then(|want| {
        v["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(want))?["browser_download_url"].as_str().map(str::to_string)
    });
    Ok(Release { version: tag.trim_start_matches('v').to_string(), installer })
}

/// True when `latest` is a higher version than `current` ("0.1.10" > "0.1.9").
pub fn is_newer(latest: &str, current: &str) -> bool {
    let nums = |s: &str| s.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    nums(latest) > nums(current)
}

fn agent(timeout: u64) -> Result<ureq::Agent, String> {
    if curvexa_core::dirs::fenced() {
        return Err("no network in a test run".into());
    }
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    Ok(ureq::AgentBuilder::new().tls_connector(std::sync::Arc::new(tls)).timeout(std::time::Duration::from_secs(timeout)).build())
}

/// The latest release. Blocks for the network round trip.
pub fn latest() -> Result<Release, String> {
    let body = agent(15)?
        .get(LATEST)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("could not reach GitHub: {e}"))?
        .into_string()
        .map_err(|e| e.to_string())?;
    parse(&body)
}

/// Downloads `url` to `dest`, calling `progress` with the share done (0 to 1).
/// Written under a temporary name first, so a broken download never looks complete.
pub fn download(url: &str, dest: &Path, progress: impl Fn(f32)) -> Result<(), String> {
    let reply = agent(600)?.get(url).call().map_err(|e| format!("could not download the update: {e}"))?;
    let total: f64 = reply.header("Content-Length").and_then(|l| l.parse().ok()).unwrap_or(0.0);
    let mut reader = reply.into_reader();
    let (mut bytes, mut buf) = (Vec::new(), vec![0u8; 1 << 16]);
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("could not download the update: {e}"))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        if total > 0.0 {
            progress((bytes.len() as f64 / total) as f32);
        }
    }
    if total > 0.0 && (bytes.len() as f64) < total {
        return Err("the download was cut short".into());
    }
    let part = dest.with_extension("part");
    std::fs::write(&part, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&part, dest).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_and_compares_versions() {
        assert_eq!(super::parse(r#"{"tag_name":"v0.1.2","name":"Curvexa 0.1.2"}"#).unwrap().version, "0.1.2");
        assert!(super::parse("{}").is_err());
        let r = super::parse(r#"{"tag_name":"v9.9.9","assets":[{"name":"Curvexa-Windows-x64-setup.exe","browser_download_url":"https://x/w"},{"name":"Curvexa-Linux-amd64.deb","browser_download_url":"https://x/l"}]}"#).unwrap();
        assert_eq!(r.installer.as_deref(), super::INSTALLER.map(|_| "https://x/w"));
        assert!(super::is_newer("0.1.10", "0.1.9"));
        assert!(super::is_newer("1.0.0", "0.9.9"));
        assert!(!super::is_newer("0.1.2", "0.1.2"));
        assert!(!super::is_newer("0.1.1", "0.1.2"));
    }
}

#[cfg(test)]
mod online {
    /// Needs the internet: `cargo test -p curvexa-script -- --ignored downloads_the_installer`.
    #[test]
    #[ignore]
    fn downloads_the_installer() {
        let r = super::latest().unwrap();
        let Some(url) = r.installer else { return };
        let dest = std::env::temp_dir().join("curvexa-update-test.exe");
        let last = std::cell::Cell::new(0.0f32);
        super::download(&url, &dest, |s| last.set(s)).unwrap();
        assert!(std::fs::metadata(&dest).unwrap().len() > 1_000_000 && last.get() > 0.99);
        assert_eq!(&std::fs::read(&dest).unwrap()[..2], b"MZ");
        std::fs::remove_file(dest).unwrap();
    }
}
