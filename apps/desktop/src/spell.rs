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
