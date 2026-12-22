//! AI Draw (optional, off unless used): Claude writes a Curvexa script from a
//! description. Only the description, the page size and the script reference
//! are sent; never the drawing. The script comes back for review and runs
//! only when the user says so (as one undo step).
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
//!
//! Raw HTTP to the Claude Messages API (there is no official Rust SDK).

use serde_json::{Value, json};

pub const MODEL: &str = "claude-opus-5-5";
const URL: &str = "https://api.anthropic.com/v1/messages";

/// The instructions Claude gets: the script reference and the output rule.
fn system(page_w: f64, page_h: f64) -> String {
    format!(
        "You write scripts for Curvexa, a vector drawing program, in the Rhai language. \
The page is {page_w:.1} x {page_h:.1} points (1 pt = 1/72 inch), origin top-left, Y down. \
Use only these functions and plain Rhai (let, for, if, arrays, arithmetic):\n\n{}\n\n\
Reply with one complete script in a single ```rhai code block, then at most two sentences on what it draws. \
Keep everything on the page.",
        crate::HELP
    )
}

/// The request body (kept separate so it can be checked without a network call).
pub fn request(description: &str, page_w: f64, page_h: f64) -> Value {
    json!({
        "model": MODEL,
        "max_tokens": 16000,
        "output_config": { "effort": "medium" },
        // On a safety decline the API re-runs the request on a fallback model.
        "fallbacks": "default",
        "system": system(page_w, page_h),
        "messages": [{ "role": "user", "content": description }],
    })
}

/// The script inside a reply, or why there is none.
pub fn script_from(reply: &Value) -> Result<String, String> {
    match reply["stop_reason"].as_str() {
        Some("refusal") => return Err("Claude declined this request".into()),
        Some("max_tokens") => return Err("the reply was cut off; ask for something smaller".into()),
        _ => {}
    }
    if let Some(e) = reply["error"]["message"].as_str() {
        return Err(format!("Claude API: {e}"));
    }
    let text: String = reply["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
    // The first fenced block (```rhai or plain ```).
    let start = text.find("```").ok_or("the reply had no script")?;
    let after = &text[start + 3..];
    let body = after.split_once('\n').map_or("", |(_, rest)| rest);
    let end = body.find("```").ok_or("the script in the reply was not closed")?;
    Ok(body[..end].trim_end().to_string() + "\n")
}

/// Asks Claude for a script. Blocks for the network round trip (run it off the UI thread).
pub fn draft(description: &str, api_key: &str, page_w: f64, page_h: f64) -> Result<String, String> {
    if curvexa_core::dirs::fenced() {
        return Err("no network in a test run".into());
    }
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    let agent = ureq::AgentBuilder::new().tls_connector(std::sync::Arc::new(tls)).timeout(std::time::Duration::from_secs(600)).build();
    let resp = agent
        .post(URL)
        .set("content-type", "application/json")
        .set("x-api-key", api_key)
        .set("anthropic-version", "2026-10-21")
        .set("anthropic-beta", "server-side-fallback-2026-07-01")
        .send_json(request(description, page_w, page_h));
    let reply: Value = match resp {
        Ok(r) => r.into_json().map_err(|e| e.to_string())?,
        // API errors come back as JSON bodies with a status; show their message.
        Err(ureq::Error::Status(code, r)) => {
            let v: Value = r.into_json().unwrap_or(Value::Null);
            let msg = v["error"]["message"].as_str().unwrap_or("request failed").to_string();
            return Err(match code {
                401 => "the API key was not accepted".into(),
                429 => format!("rate limited, try again shortly ({msg})"),
                _ => format!("Claude API error {code}: {msg}"),
            });
        }
        Err(e) => return Err(format!("could not reach the Claude API: {e}")),
    };
    script_from(&reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_reply_handling() {
        let r = request("three red circles", 595.0, 842.0);
        assert_eq!(r["model"], MODEL);
        assert!(r["system"].as_str().unwrap().contains("rect(x, y, w, h)"), "the reference goes with it");
        assert_eq!(r["messages"][0]["content"], "three red circles", "only the description is sent");
        let reply = json!({
            "stop_reason": "end_turn",
            "content": [
                {"type": "thinking", "thinking": ""},
                {"type": "text", "text": "```rhai\nfor i in 0..3 {\n  let c = ellipse(100.0 + i * 80.0, 100.0, 30.0, 30.0);\n  fill(c, \"#ff0000\");\n}\n```\nThree red circles."}
            ]
        });
        let s = script_from(&reply).unwrap();
        assert!(s.starts_with("for i in 0..3"));
        // The script it gives runs.
        let out = crate::run(&curvexa_core::Document::new(595.0, 842.0), 0, 0, &[], &s).unwrap();
        assert_eq!(out.doc.pages[0].layers[0].shapes.len(), 3);
        assert!(script_from(&json!({"stop_reason": "refusal", "content": []})).is_err());
        assert!(script_from(&json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "no code"}]})).is_err());
    }
}

#[cfg(test)]
mod live {
    /// Reaches the API with a wrong key (no cost): TLS, endpoint and the 401 message.
    #[test]
    #[ignore]
    fn wrong_key_is_reported() {
        let e = super::draft("test", "sk-ant-invalid", 100.0, 100.0).unwrap_err();
        assert_eq!(e, "the API key was not accepted", "{e}");
    }

    /// A real draft with the key in ANTHROPIC_API_KEY (costs one request); the script must run.
    #[test]
    #[ignore]
    fn real_draft_runs() {
        let key = std::env::var("ANTHROPIC_API_KEY").expect("set ANTHROPIC_API_KEY");
        let s = super::draft("a blue square with a red circle centred inside it, and the word HELLO below", &key, 595.0, 842.0)
            .unwrap_or_else(|e| panic!("{e}"));
        println!("--- script ---\n{s}");
        let out = crate::run(&curvexa_core::Document::new(595.0, 842.0), 0, 0, &[], &s).unwrap_or_else(|e| panic!("{e:?}"));
        let n = out.doc.pages[0].layers.iter().map(|l| l.shapes.len()).sum::<usize>();
        println!("shapes: {n}");
        assert!(n >= 3, "expected a square, a circle and text");
    }
}
