//! Spell checking through Windows' own spell checker (ISpellChecker), in the
//! user's language, so Curvexa ships no dictionaries. Elsewhere it reports
//! that spell checking is not available.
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

#[cfg(not(windows))]
mod imp {
    use super::Miss;
    const NONE: &str = "spell checking uses the Windows spell checker and is not available on this system";
    pub fn language() -> Result<String, String> {
        Err(NONE.into())
    }
    pub fn check(_: &str) -> Result<Vec<Miss>, String> {
        Err(NONE.into())
    }
    pub fn add(_: &str) -> Result<(), String> {
        Err(NONE.into())
    }
    pub fn ignore(_: &str) -> Result<(), String> {
        Err(NONE.into())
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

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn flags_a_misspelling_with_suggestions() {
        let Ok(lang) = super::language() else { return eprintln!("no Windows dictionary; skipped") };
        let m = super::check("The meteorite fell on teh ice.").unwrap();
        let miss = m.iter().find(|m| m.word == "teh").unwrap_or_else(|| panic!("{lang}: {m:?}"));
        assert_eq!((miss.start, miss.len), (22, 3));
        assert!(miss.suggestions.iter().any(|s| s == "the"), "{:?}", miss.suggestions);
        assert!(super::check("Iron meteorites contain nickel.").unwrap().is_empty());
    }
}
