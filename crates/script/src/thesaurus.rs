//! Text > Thesaurus: synonyms and related words from the free Datamuse
//! service (api.datamuse.com, no key). Only the word asked about is sent,
//! and only when the user clicks Look Up.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

/// What to look for.
pub const RELATIONS: [(&str, &str); 4] = [("Synonyms", "rel_syn"), ("Similar meaning", "ml"), ("Opposites", "rel_ant"), ("Rhymes", "rel_rhy")];

/// The words from a Datamuse reply, best first.
pub fn parse(json: &str) -> Result<Vec<String>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(v.as_array().ok_or("unexpected reply")?.iter().filter_map(|w| w.get("word")?.as_str().map(str::to_string)).collect())
}

/// Looks `word` up (`rel` from [`RELATIONS`]). Blocks for the network round trip.
pub fn lookup(word: &str, rel: &str) -> Result<Vec<String>, String> {
    let word = word.trim();
    if word.is_empty() || word.len() > 60 {
        return Err("type one word or a short phrase".into());
    }
    if curvexa_core::dirs::fenced() {
        return Err("no network in a test run".into());
    }
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    let agent = ureq::AgentBuilder::new().tls_connector(std::sync::Arc::new(tls)).timeout(std::time::Duration::from_secs(15)).build();
    let body = agent
        .get("https://api.datamuse.com/words")
        .query(rel, word)
        .query("max", "40")
        .call()
        .map_err(|e| format!("could not reach the thesaurus service: {e}"))?
        .into_string()
        .map_err(|e| e.to_string())?;
    parse(&body)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_a_reply() {
        let r = super::parse(r#"[{"word":"glad","score":1200},{"word":"cheerful","score":900}]"#).unwrap();
        assert_eq!(r, vec!["glad", "cheerful"]);
        assert!(super::parse("{}").is_err());
    }
}
