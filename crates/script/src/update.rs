//! Help > Check for Updates: asks GitHub for the latest Curvexa release.
//! Nothing is sent but the request itself, and only when the user asks.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

const LATEST: &str = "https://api.github.com/repos/kishangeo/curvexa/releases/latest";

/// The version ("0.1.2") in a GitHub latest-release reply.
pub fn parse(json: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let tag = v.get("tag_name").and_then(|t| t.as_str()).ok_or("unexpected reply")?;
    Ok(tag.trim_start_matches('v').to_string())
}

/// True when `latest` is a higher version than `current` ("0.1.10" > "0.1.9").
pub fn is_newer(latest: &str, current: &str) -> bool {
    let nums = |s: &str| s.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    nums(latest) > nums(current)
}

/// The latest released version. Blocks for the network round trip.
pub fn latest() -> Result<String, String> {
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    let agent = ureq::AgentBuilder::new().tls_connector(std::sync::Arc::new(tls)).timeout(std::time::Duration::from_secs(15)).build();
    let body = agent
        .get(LATEST)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("could not reach GitHub: {e}"))?
        .into_string()
        .map_err(|e| e.to_string())?;
    parse(&body)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_and_compares_versions() {
        assert_eq!(super::parse(r#"{"tag_name":"v0.1.2","name":"Curvexa 0.1.2"}"#).unwrap(), "0.1.2");
        assert!(super::parse("{}").is_err());
        assert!(super::is_newer("0.1.10", "0.1.9"));
        assert!(super::is_newer("1.0.0", "0.9.9"));
        assert!(!super::is_newer("0.1.2", "0.1.2"));
        assert!(!super::is_newer("0.1.1", "0.1.2"));
    }
}
