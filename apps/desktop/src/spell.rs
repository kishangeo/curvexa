//! Spell checking through the system's own spell checker, in the user's language, so
//! Curvexa ships no dictionaries: ISpellChecker on Windows, NSSpellChecker on macOS,
//! and hunspell or aspell on Linux.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

/// A word the checker flags, by character index into the checked text.
#[derive(Clone, Debug, PartialEq)]
pub struct Miss {
    pub start: usize,
    pub len: usize,
    pub word: String,
    /// The checker's suggestions, best first (a single sure replacement, or a few).
    pub suggestions: Vec<String>,
    /// Text to delete (a repeated word) rather than correct.
    pub delete: bool,
}

#[cfg(windows)]
mod imp {
    use super::Miss;
    use windows::Win32::Globalization::{CORRECTIVE_ACTION_DELETE, CORRECTIVE_ACTION_REPLACE, GetUserDefaultLocaleName, ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
    use windows::core::{HSTRING, PWSTR};

    thread_local! {
        static CHECKER: Result<(ISpellChecker, String), String> = open();
    }

    fn open() -> Result<(ISpellChecker, String), String> {
        unsafe {
            // The UI thread may already be in an apartment; that is fine.
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let factory: ISpellCheckerFactory = CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| format!("Windows spell checker unavailable: {e}"))?;
            let mut buf = [0u16; 85];
            let n = GetUserDefaultLocaleName(&mut buf);
            let user = String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize]);
            for lang in [user.as_str(), "en-US", "en-GB"] {
                if !lang.is_empty() && factory.IsSupported(&HSTRING::from(lang)).is_ok_and(|b| b.as_bool()) {
                    let c = factory.CreateSpellChecker(&HSTRING::from(lang)).map_err(|e| e.to_string())?;
                    return Ok((c, lang.to_string()));
                }
            }
            Err("no spelling dictionary is installed in Windows (Settings > Time & language > Language)".into())
        }
    }

    unsafe fn take(p: PWSTR) -> String {
        let s = unsafe { p.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        s
    }

    pub fn language() -> Result<String, String> {
        CHECKER.with(|c| c.as_ref().map(|c| c.1.clone()).map_err(Clone::clone))
    }

    pub fn check(text: &str) -> Result<Vec<Miss>, String> {
        CHECKER.with(|c| {
            let (checker, _) = c.as_ref().map_err(Clone::clone)?;
            let wide: Vec<u16> = text.encode_utf16().collect();
            // UTF-16 index -> character index.
            let mut char_at = Vec::with_capacity(wide.len() + 1);
            for (ci, ch) in text.chars().enumerate() {
                (0..ch.len_utf16()).for_each(|_| char_at.push(ci));
            }
            char_at.push(text.chars().count());
            let mut out = vec![];
            unsafe {
                let errors = checker.Check(&HSTRING::from(text)).map_err(|e| e.to_string())?;
                loop {
                    let mut e = None;
                    if errors.Next(&mut e).is_err() {
                        break;
                    }
                    let Some(e) = e else { break };
                    let (s, l) = (e.StartIndex().unwrap_or(0) as usize, e.Length().unwrap_or(0) as usize);
                    let (s, end) = (s.min(wide.len()), (s + l).min(wide.len()));
                    let word = String::from_utf16_lossy(&wide[s..end]);
                    let action = e.CorrectiveAction().unwrap_or_default();
                    let mut suggestions = vec![];
                    if action == CORRECTIVE_ACTION_REPLACE {
                        if let Ok(r) = e.Replacement() {
                            suggestions.push(take(r));
                        }
                    } else if action != CORRECTIVE_ACTION_DELETE {
                        if let Ok(list) = checker.Suggest(&HSTRING::from(word.as_str())) {
                            let mut one = [PWSTR::null()];
                            while suggestions.len() < 6 && list.Next(&mut one, None).0 == 0 && !one[0].is_null() {
                                suggestions.push(take(one[0]));
                            }
                        }
                    }
                    out.push(Miss { start: char_at[s], len: char_at[end] - char_at[s], word, suggestions, delete: action == CORRECTIVE_ACTION_DELETE });
                }
            }
            Ok(out)
        })
    }

    /// Adds a word to the user's Windows dictionary (kept for every program that uses it).
    pub fn add(word: &str) -> Result<(), String> {
        CHECKER.with(|c| unsafe { c.as_ref().map_err(Clone::clone)?.0.Add(&HSTRING::from(word)).map_err(|e| e.to_string()) })
    }

    /// Ignores a word until Curvexa closes.
    pub fn ignore(word: &str) -> Result<(), String> {
        CHECKER.with(|c| unsafe { c.as_ref().map_err(Clone::clone)?.0.Ignore(&HSTRING::from(word)).map_err(|e| e.to_string()) })
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Miss;
    use objc2_app_kit::NSSpellChecker;
    use objc2_foundation::{NSRange, NSString};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Ignored words are kept under this document tag until Curvexa closes.
    const TAG: isize = 1;

    pub fn language() -> Result<String, String> {
        Ok(NSSpellChecker::sharedSpellChecker().language().to_string())
    }

    /// The system's spelling service starts on first use, and until it is up every text comes
    /// back as correct. So a non-word is asked about until it is flagged, for up to 15 s.
    fn ready(checker: &NSSpellChecker, lang: &NSString) -> Result<(), String> {
        static UP: AtomicBool = AtomicBool::new(false);
        let start = std::time::Instant::now();
        while !UP.load(Ordering::Relaxed) {
            // SAFETY: the word count may be null.
            let r = unsafe { checker.checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount(&NSString::from_str("qzxvkj"), 0, Some(lang), false, 0, std::ptr::null_mut()) };
            UP.store(r.length > 0, Ordering::Relaxed);
            if r.length == 0 {
                if start.elapsed().as_secs() >= 15 {
                    return Err("the Mac's spelling service is not answering; try again in a moment".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
        Ok(())
    }

    pub fn check(text: &str) -> Result<Vec<Miss>, String> {
        let checker = NSSpellChecker::sharedSpellChecker();
        // Naming the language stops the checker guessing one from a short text.
        let lang = checker.language();
        ready(&checker, &lang)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        let chars = |to: usize| String::from_utf16_lossy(&wide[..to]).chars().count();
        let s = NSString::from_str(text);
        let (mut out, mut at) = (vec![], 0);
        while at < wide.len() {
            // SAFETY: the word count may be null.
            let r = unsafe { checker.checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount(&s, at as isize, Some(&lang), false, TAG, std::ptr::null_mut()) };
            let end = r.location.saturating_add(r.length);
            if r.length == 0 || end > wide.len() {
                break;
            }
            let guesses = checker.guessesForWordRange_inString_language_inSpellDocumentWithTag(NSRange::new(r.location, r.length), &s, Some(&lang), TAG);
            let suggestions = guesses.map_or(vec![], |g| g.iter().take(6).map(|w| w.to_string()).collect());
            let start = chars(r.location);
            out.push(Miss { start, len: chars(end) - start, word: String::from_utf16_lossy(&wide[r.location..end]), suggestions, delete: false });
            at = end;
        }
        Ok(out)
    }

    pub fn add(word: &str) -> Result<(), String> {
        NSSpellChecker::sharedSpellChecker().learnWord(&NSString::from_str(word));
        Ok(())
    }

    pub fn ignore(word: &str) -> Result<(), String> {
        NSSpellChecker::sharedSpellChecker().ignoreWord_inSpellDocumentWithTag(&NSString::from_str(word), TAG);
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use super::Miss;
    use std::collections::HashSet;
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::sync::{Mutex, OnceLock};

    static CHECKER: OnceLock<Option<(&str, String)>> = OnceLock::new();
    static IGNORED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

    /// Runs the checker in the "pipe" mode hunspell and aspell share (`-a`) on `input`.
    fn pipe(tool: &str, lang: &str, input: String) -> Option<String> {
        let utf8: &[&str] = if tool == "aspell" { &["--encoding=utf-8"] } else { &["-i", "UTF-8"] };
        let mut p = Command::new(tool).args(["-a", "-d", lang]).args(utf8).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut stdin = p.stdin.take()?;
        // Written beside the reading, so a long text cannot fill both pipes and stop.
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let out = p.wait_with_output().ok()?;
        let _ = writer.join();
        let s = String::from_utf8_lossy(&out.stdout).into_owned();
        s.starts_with("@(#)").then_some(s)
    }

    /// The first checker with a dictionary for the user's language, else for English.
    fn open() -> Result<(&'static str, &'static str), String> {
        let c = CHECKER.get_or_init(|| {
            let user = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty()).unwrap_or_default();
            let user = user.split(['.', '@']).next().unwrap_or("").to_string();
            [user.as_str(), "en_US", "en_GB"].into_iter().filter(|l| l.len() > 1 && *l != "POSIX").find_map(|l| ["hunspell", "aspell"].into_iter().find(|t| pipe(t, l, String::new()).is_some()).map(|t| (t, l.to_string())))
        });
        c.as_ref().map(|(t, l)| (*t, l.as_str())).ok_or("install hunspell (or aspell) and a dictionary, for example hunspell-en-us, to check spelling".into())
    }

    pub fn language() -> Result<String, String> {
        open().map(|(_, l)| l.to_string())
    }

    pub fn check(text: &str) -> Result<Vec<Miss>, String> {
        let (tool, lang) = open()?;
        // One word per line ("^" marks it as text, not a command): one answer each, a blank line after.
        let words = words(text);
        let input: String = words.iter().map(|(_, w)| format!("^{w}\n")).collect();
        let reply = pipe(tool, lang, input).ok_or("the spell checker did not answer")?;
        let ignored = IGNORED.lock().unwrap();
        let mut out = vec![];
        let mut at = 0;
        for line in reply.lines().skip(1) {
            if line.is_empty() {
                at += 1;
                continue;
            }
            let Some((start, word)) = words.get(at) else { break };
            if !line.starts_with(['&', '#', '?']) || ignored.as_ref().is_some_and(|i| i.contains(word)) || out.last().is_some_and(|m: &Miss| m.start == *start) {
                continue;
            }
            let suggestions = line.split_once(": ").map_or(vec![], |(_, s)| s.split(", ").take(6).map(str::to_string).collect());
            out.push(Miss { start: *start, len: word.chars().count(), word: word.clone(), suggestions, delete: false });
        }
        Ok(out)
    }

    /// The words of a text (letters, with apostrophes inside), each with its character index.
    fn words(text: &str) -> Vec<(usize, String)> {
        let c: Vec<char> = text.chars().collect();
        let mut out = vec![];
        let mut i = 0;
        while i < c.len() {
            let from = i;
            while i < c.len() && (c[i].is_alphanumeric() || (matches!(c[i], '\'' | '\u{2019}') && i > from && c.get(i + 1).is_some_and(|n| n.is_alphabetic()))) {
                i += 1;
            }
            if i > from && !c[from..i].iter().any(|c| c.is_numeric()) {
                out.push((from, c[from..i].iter().collect()));
            }
            i = i.max(from + 1);
        }
        out
    }

    pub fn add(word: &str) -> Result<(), String> {
        let (tool, lang) = open()?;
        pipe(tool, lang, format!("*{word}\n#\n")).map(drop).ok_or("the spell checker did not answer".into())
    }

    pub fn ignore(word: &str) -> Result<(), String> {
        IGNORED.lock().unwrap().get_or_insert_default().insert(word.to_string());
        Ok(())
    }
}

pub use imp::{add, check, ignore, language};

/// Simple grammar rules, checked on every system: "a" or "an" before the wrong sound, a sentence
/// that starts with a small letter, two spaces in a row, and a space before punctuation.
pub fn grammar(text: &str) -> Vec<Miss> {
    let c: Vec<char> = text.chars().collect();
    let word_at = |i: usize| -> String { c[i..].iter().take_while(|ch| ch.is_alphabetic() || **ch == '\'').collect() };
    let miss = |start: usize, len: usize, fix: String| Miss { start, len, word: c[start..start + len].iter().collect(), suggestions: vec![fix], delete: false };
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        let starts_word = c[i].is_alphabetic() && (i == 0 || !(c[i - 1].is_alphabetic() || c[i - 1] == '\''));
        if starts_word {
            let w = word_at(i);
            let n = w.chars().count();
            // "a" or "an" against the word after it.
            let low = w.to_lowercase();
            if (low == "a" || low == "an") && c.get(i + n) == Some(&' ') {
                let next = word_at(i + n + 1);
                let nl = next.to_lowercase();
                let spelled = next.chars().count() > 1 && next.chars().all(char::is_uppercase);
                let vowel_sound = match nl.chars().next() {
                    Some('a' | 'e' | 'i' | 'o') => !["one", "once", "eu", "ew"].iter().any(|p| nl.starts_with(p)),
                    Some('u') => !["uni", "use", "usu", "uti", "ura", "uro", "ubi", "uk"].iter().any(|p| nl.starts_with(p)),
                    Some('h') => ["hour", "honest", "honor", "honour", "heir"].iter().any(|p| nl.starts_with(p)),
                    _ => false,
                };
                if !nl.is_empty() && !spelled && nl.chars().count() > 1 && vowel_sound != (low == "an") {
                    let fix = if vowel_sound { "an" } else { "a" };
                    out.push(miss(i, n, if w.starts_with('A') { fix.replacen('a', "A", 1) } else { fix.to_string() }));
                }
            }
            // A sentence starting with a small letter.
            let mut k = i;
            while k > 0 && c[k - 1] == ' ' {
                k -= 1;
            }
            if k < i && k > 0 && matches!(c[k - 1], '.' | '?' | '!') && c[i].is_lowercase() {
                let before: String = c[..k - 1].iter().rev().take_while(|ch| ch.is_alphanumeric() || **ch == '.').collect::<Vec<_>>().into_iter().rev().collect();
                let short = ["e.g", "i.e", "etc", "vs", "fig", "al", "cf", "ca", "no", "dr", "mr", "mrs", "ms", "prof", "st", "approx", "eq", "ref"];
                if !(before.chars().count() <= 1 || before.contains('.') || before.chars().all(|ch| ch.is_numeric()) || short.contains(&before.to_lowercase().as_str())) {
                    let mut fixed: String = c[i].to_uppercase().collect();
                    fixed.extend(w.chars().skip(1));
                    out.push(miss(i, n, fixed));
                }
            }
            i += n.max(1);
            continue;
        }
        if c[i] == ' ' && c.get(i + 1) == Some(&' ') {
            let n = c[i..].iter().take_while(|ch| **ch == ' ').count();
            out.push(miss(i, n, " ".into()));
            i += n;
            continue;
        }
        if c[i] == ' ' && i > 0 && c[i - 1].is_alphanumeric() && matches!(c.get(i + 1), Some(',' | '.' | ';' | ':' | '?' | '!')) && c.get(i + 2).is_none_or(|ch| ch.is_whitespace()) {
            out.push(miss(i, 2, c[i + 1].to_string()));
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod grammar_tests {
    #[test]
    fn grammar_rules_flag_and_fix() {
        let m = super::grammar("It was a iron meteorite. it fell in an hour  near an university , e.g. on ice. A MRI scan.");
        let got: Vec<(&str, &str)> = m.iter().map(|m| (m.word.as_str(), m.suggestions[0].as_str())).collect();
        assert_eq!(got, vec![("a", "an"), ("it", "It"), ("  ", " "), ("an", "a"), (" ,", ",")]);
        assert!(super::grammar("An hour, a user, an apple. The end, e.g. this one. Fig. 2 shows it.").is_empty());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn flags_a_misspelling_with_suggestions() {
        let Ok(lang) = super::language() else { return eprintln!("no dictionary; skipped") };
        let m = super::check("The meteorite fell on teh ice.").unwrap();
        let miss = m.iter().find(|m| m.word == "teh").unwrap_or_else(|| panic!("{lang}: {m:?}"));
        assert_eq!((miss.start, miss.len), (22, 3));
        assert!(miss.suggestions.iter().any(|s| s == "the"), "{:?}", miss.suggestions);
        assert!(super::check("Iron meteorites contain nickel.").unwrap().is_empty());
        // Two on two lines, past an accent: each at its own place.
        let m = super::check("The caf\u{E9} on teh corner,\nand teh other, isn't open.").unwrap();
        let at: Vec<usize> = m.iter().filter(|m| m.word == "teh").map(|m| m.start).collect();
        assert_eq!(at, vec![12, 28], "{m:?}");
        assert!(!m.iter().any(|m| m.word.starts_with("isn")), "{m:?}");
    }
}
