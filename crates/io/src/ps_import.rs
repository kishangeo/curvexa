//! Reading EPS and PostScript: the file is a program, so it is run. What it draws is written as a
//! PDF, and the PDF reader makes objects of that: texts, spot inks and gradients come in one way.
//! Here: the language. `ps_import/draw.rs` has the drawing, `ps_import/fonts.rs` the fonts.
//! Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

mod draw;
mod fonts;

use crate::pdf_import::Report;
use curvexa_core::Document;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

type R<T = ()> = Result<T, E>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum E {
    /// A PostScript error, by name.
    Err(&'static str),
    Exit,
    Stop,
    Quit,
    /// It never ends, or takes too much memory.
    Over,
}

const TYPE: E = E::Err("typecheck");
const RANGE: E = E::Err("rangecheck");
const SYNTAX: E = E::Err("syntaxerror");

/// What a program may hold in memory, in bytes, and how long it may run: damaged files loop.
const MOST: usize = 1 << 30;
const LONGEST: std::time::Duration = std::time::Duration::from_secs(20);

thread_local! {
    /// The bytes the program holds, about.
    static HELD: Cell<usize> = const { Cell::new(0) };
}

fn hold(bytes: usize) {
    HELD.set(HELD.get() + bytes);
}

/// The contents of a string or an array, counted.
struct Held<T>(Vec<T>);

impl<T> Held<T> {
    fn new(v: Vec<T>) -> Self {
        hold(size_of_val(&v[..]) + 64);
        Held(v)
    }
}

impl<T> Drop for Held<T> {
    fn drop(&mut self) {
        HELD.set(HELD.get().saturating_sub(size_of_val(&self.0[..]) + 64));
    }
}

/// Part of a string or an array: parts share what they are parts of.
struct Slice<T> {
    data: Rc<RefCell<Held<T>>>,
    at: usize,
    len: usize,
}

impl<T> Clone for Slice<T> {
    fn clone(&self) -> Self {
        Slice { data: self.data.clone(), at: self.at, len: self.len }
    }
}

impl<T: Clone> Slice<T> {
    fn new(v: Vec<T>) -> Self {
        let len = v.len();
        Slice { data: Rc::new(RefCell::new(Held::new(v))), at: 0, len }
    }
    fn vec(&self) -> Vec<T> {
        self.data.borrow().0[self.at..self.at + self.len].to_vec()
    }
    fn get(&self, i: usize) -> R<T> {
        if i < self.len { Ok(self.data.borrow().0[self.at + i].clone()) } else { Err(RANGE) }
    }
    fn part(&self, at: usize, len: usize) -> R<Self> {
        if at.checked_add(len).is_some_and(|e| e <= self.len) { Ok(Slice { data: self.data.clone(), at: self.at + at, len }) } else { Err(RANGE) }
    }
    fn write(&self, at: usize, v: &[T]) -> R {
        let to = self.part(at, v.len())?;
        self.data.borrow_mut().0[to.at..to.at + to.len].clone_from_slice(v);
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Name(u32),
    Int(i64),
    Real(u64),
    Bool(bool),
    Ptr(usize),
}

type Entries = Rc<RefCell<BTreeMap<Key, Obj>>>;

#[derive(Default)]
struct Dict(Entries);

thread_local! {
    /// What dictionaries held before each change since a `save`: `restore` puts it back.
    static UNDO: RefCell<Vec<(Entries, Key, Option<Obj>)>> = const { RefCell::new(vec![]) };
    /// Changes are remembered: something is saved, and memory is not the kind that stays.
    static SAVED: Cell<bool> = const { Cell::new(false) };
}

impl Dict {
    fn get(&self, k: Key) -> Option<Obj> {
        self.0.borrow().get(&k).cloned()
    }
    fn put(&self, k: Key, v: Obj) {
        let old = self.0.borrow_mut().insert(k, v);
        self.changed(k, old);
    }
    fn cut(&self, k: Key) {
        let old = self.0.borrow_mut().remove(&k);
        self.changed(k, old);
    }
    fn changed(&self, k: Key, old: Option<Obj>) {
        // (An entry is not taken off again: a program that makes ten million is over too.)
        if old.is_none() {
            hold(100);
        }
        if SAVED.get() {
            hold(size_of::<(Entries, Key, Option<Obj>)>());
            UNDO.with_borrow_mut(|u| u.push((self.0.clone(), k, old)));
        }
    }
    fn all(&self) -> Vec<(Key, Obj)> {
        self.0.borrow().iter().map(|(k, v)| (*k, v.clone())).collect()
    }
}

#[derive(Clone)]
enum V {
    Null,
    Mark,
    Bool(bool),
    Int(i64),
    Real(f64),
    Name(u32),
    Str(Slice<u8>),
    Arr(Slice<Obj>),
    Dict(Rc<Dict>),
    Op(usize),
    File(Rc<File>),
    Save(usize),
}

#[derive(Clone)]
struct Obj {
    v: V,
    /// Runs when met (a name is looked up, a procedure done), else it is only a value.
    x: bool,
}

impl From<V> for Obj {
    fn from(v: V) -> Obj {
        Obj { v, x: false }
    }
}

enum Filter {
    Hex,
    A85,
    Lzw(bool, Predictor),
    Flate(Predictor),
    Run,
    Jpeg,
    /// Up to the nth time these bytes come, or so many bytes.
    Sub(usize, Vec<u8>),
}

/// Predictor, colours, bits, columns.
type Predictor = (i64, usize, usize, usize);

#[derive(Default)]
struct File {
    data: RefCell<Rc<Vec<u8>>>,
    pos: Cell<usize>,
    shut: Cell<bool>,
    /// Still to be decoded, when it is first read: until then the source has the program going on.
    from: RefCell<Option<(Obj, Filter)>>,
    /// Decrypted from the rest of a file, there from a place on, in hexadecimal or not.
    eexec: Option<(Rc<File>, usize, bool)>,
}

impl File {
    fn new(b: Vec<u8>) -> Rc<File> {
        Rc::new(File { data: RefCell::new(Rc::new(b)), ..Default::default() })
    }
    /// The next bytes, `n` at most.
    fn take(&self, n: usize) -> Vec<u8> {
        let d = self.data.borrow();
        let at = self.pos.get().min(d.len());
        let to = at.saturating_add(n).min(d.len());
        self.pos.set(to);
        d[at..to].to_vec()
    }
    fn close(&self) {
        if self.shut.replace(true) {
            return;
        }
        // What was not read of the encrypted part is program again.
        if let Some((from, start, hex)) = &self.eexec {
            let used = self.pos.get() + 4;
            let d = from.data.borrow();
            let to = if *hex { d[*start..].iter().enumerate().filter(|(_, c)| c.is_ascii_hexdigit()).nth(2 * used - 1).map_or(d.len(), |x| start + x.0 + 1) } else { (start + used).min(d.len()) };
            from.pos.set(to);
        }
    }
}

type F = fn(&mut Ps) -> R;

struct Ps {
    names: Vec<Rc<str>>,
    ids: HashMap<Rc<str>, u32>,
    ops: Vec<(&'static str, F)>,
    stack: Vec<Obj>,
    /// What the running operator took, put back if it fails.
    taken: Vec<Obj>,
    dicts: Vec<Rc<Dict>>,
    system: Rc<Dict>,
    user: Rc<Dict>,
    errors: Rc<Dict>,
    /// Resources by category and name.
    resources: HashMap<u32, Rc<Dict>>,
    files: Vec<Rc<File>>,
    depth: usize,
    steps: u64,
    began: std::time::Instant,
    seed: i64,
    /// What went wrong, and where.
    wrong: String,
    failing: bool,
    /// The name an operator looked for last.
    sought: Option<u32>,
    g: draw::G,
    gs: Vec<draw::G>,
    /// The drawing states there were at each save, the last of them, and the changes to dictionaries.
    saves: Vec<(usize, draw::G, usize)>,
    global: bool,
    out: draw::Out,
    text: fonts::Fonts,
}

fn white(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn special(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

impl Ps {
    fn new(out: draw::Out) -> Ps {
        let mut p = Ps {
            names: vec![],
            ids: HashMap::new(),
            ops: [LANGUAGE, draw::DRAWING, fonts::FONTS].concat(),
            stack: vec![],
            taken: vec![],
            dicts: vec![],
            system: Default::default(),
            user: Default::default(),
            errors: Default::default(),
            resources: HashMap::new(),
            files: vec![],
            depth: 0,
            steps: 0,
            began: std::time::Instant::now(),
            seed: 1,
            wrong: String::new(),
            sought: None,
            failing: false,
            g: Default::default(),
            gs: vec![],
            saves: vec![],
            global: false,
            out,
            text: Default::default(),
        };
        for i in 0..p.ops.len() {
            let n = p.name(p.ops[i].0);
            p.system.put(Key::Name(n), Obj { v: V::Op(i), x: true });
        }
        // Programs wrap what an error does in something of their own.
        let (errors, same) = (Rc::new(Dict::default()), p.key("handleerror"));
        let nothing = p.system.get(same).unwrap();
        for n in ["handleerror", "configurationerror", "dictfull", "dictstackoverflow", "dictstackunderflow", "execstackoverflow", "interrupt", "invalidaccess", "invalidexit", "invalidfileaccess", "invalidfont", "invalidrestore", "ioerror", "limitcheck", "nocurrentpoint", "rangecheck", "stackoverflow", "stackunderflow", "syntaxerror", "timeout", "typecheck", "undefined", "undefinedfilename", "undefinedresource", "undefinedresult", "unmatchedmark", "unregistered", "VMerror"] {
            let k = p.key(n);
            errors.put(k, nothing.clone());
        }
        // Fonts are a kind of resource; systems before that had them in a dictionary of their own.
        let (fonts, shared) = (p.category("Font"), Rc::new(Dict::default()));
        for (n, v) in [
            ("systemdict", V::Dict(p.system.clone())),
            ("globaldict", V::Dict(shared.clone())),
            ("shareddict", V::Dict(shared.clone())),
            ("SharedFontDirectory", V::Dict(fonts.clone())),
            ("userdict", V::Dict(p.user.clone())),
            ("$error", V::Dict(p.errors.clone())),
            ("errordict", V::Dict(errors)),
            ("statusdict", V::Dict(Default::default())),
            ("FontDirectory", V::Dict(fonts.clone())),
            ("GlobalFontDirectory", V::Dict(fonts)),
            ("true", V::Bool(true)),
            ("false", V::Bool(false)),
            ("null", V::Null),
            ("mark", V::Mark),
            ("[", V::Mark),
            ("<<", V::Mark),
            ("languagelevel", V::Int(3)),
            ("version", V::Str(Slice::new(b"3010".to_vec()))),
            ("product", V::Str(Slice::new(b"Curvexa".to_vec()))),
            ("revision", V::Int(1)),
            ("serialnumber", V::Int(1)),
            ("StandardEncoding", V::Null),
            ("ISOLatin1Encoding", V::Null),
        ] {
            let k = p.key(n);
            p.system.put(k, v.into());
        }
        p.encodings();
        let bools = [("newerror", V::Bool(false)), ("errorname", V::Null), ("command", V::Null)];
        for (n, v) in bools {
            let k = p.key(n);
            p.errors.put(k, v.into());
        }
        p.dicts = vec![p.system.clone(), shared, p.user.clone()];
        p
    }

    fn name(&mut self, s: &str) -> u32 {
        if let Some(i) = self.ids.get(s) {
            return *i;
        }
        hold(100 + s.len());
        let s: Rc<str> = s.into();
        self.names.push(s.clone());
        self.ids.insert(s, self.names.len() as u32 - 1);
        self.names.len() as u32 - 1
    }

    /// Names are bytes; each byte is a letter here.
    fn name_of(&mut self, b: &[u8]) -> u32 {
        match std::str::from_utf8(b) {
            Ok(s) if s.is_ascii() => self.name(s),
            _ => self.name(&b.iter().map(|c| *c as char).collect::<String>()),
        }
    }

    fn key(&mut self, s: &str) -> Key {
        Key::Name(self.name(s))
    }

    fn at(&mut self, d: &Dict, s: &str) -> Option<Obj> {
        let k = self.key(s);
        d.get(k)
    }

    fn category(&mut self, s: &str) -> Rc<Dict> {
        let n = self.name(s);
        self.resources.entry(n).or_default().clone()
    }

    fn push(&mut self, v: V) {
        self.stack.push(v.into());
    }

    fn pop(&mut self) -> R<Obj> {
        let o = self.stack.pop().ok_or(E::Err("stackunderflow"))?;
        self.taken.push(o.clone());
        Ok(o)
    }

    fn num(&mut self) -> R<f64> {
        num(&self.pop()?)
    }

    fn int(&mut self) -> R<i64> {
        match self.pop()?.v {
            V::Int(i) => Ok(i),
            V::Real(r) if r == r.trunc() => Ok(r as i64),
            _ => Err(TYPE),
        }
    }

    fn count(&mut self) -> R<usize> {
        usize::try_from(self.int()?).map_err(|_| RANGE)
    }

    fn bool(&mut self) -> R<bool> {
        match self.pop()?.v {
            V::Bool(b) => Ok(b),
            _ => Err(TYPE),
        }
    }

    fn str(&mut self) -> R<Slice<u8>> {
        match self.pop()?.v {
            V::Str(s) => Ok(s),
            _ => Err(TYPE),
        }
    }

    fn arr(&mut self) -> R<Slice<Obj>> {
        match self.pop()?.v {
            V::Arr(a) => Ok(a),
            _ => Err(TYPE),
        }
    }

    fn dict(&mut self) -> R<Rc<Dict>> {
        match self.pop()?.v {
            V::Dict(d) => Ok(d),
            _ => Err(TYPE),
        }
    }

    fn file(&mut self) -> R<Rc<File>> {
        match self.pop()?.v {
            V::File(f) => Ok(f),
            _ => Err(TYPE),
        }
    }

    fn sym(&mut self) -> R<u32> {
        let o = self.pop()?;
        self.as_name(&o).ok_or(TYPE)
    }

    fn as_name(&mut self, o: &Obj) -> Option<u32> {
        match &o.v {
            V::Name(n) => Some(*n),
            V::Str(s) => Some(self.name_of(&s.vec())),
            _ => None,
        }
    }

    fn as_key(&mut self, o: &Obj) -> R<Key> {
        self.sought = if let V::Name(n) = o.v { Some(n) } else { None };
        Ok(match &o.v {
            V::Str(s) => Key::Name(self.name_of(&s.vec())),
            V::Name(n) => Key::Name(*n),
            V::Int(i) => Key::Int(*i),
            V::Real(r) if *r == r.trunc() && r.abs() < 1e15 => Key::Int(*r as i64),
            V::Real(r) => Key::Real(r.to_bits()),
            V::Bool(b) => Key::Bool(*b),
            V::Dict(d) => Key::Ptr(Rc::as_ptr(d) as usize),
            V::Arr(a) => Key::Ptr(Rc::as_ptr(&a.data) as usize + a.at),
            V::Op(i) => Key::Ptr(*i),
            _ => return Err(TYPE),
        })
    }

    /// Limits a program may ask for: as much as it likes.
    fn plenty(&mut self, of: &[&str]) {
        let d = Dict::default();
        for n in of {
            d.put(Key::Name(self.name(n)), V::Int(1_000_000).into());
        }
        self.push(V::Dict(Rc::new(d)));
    }

    fn from_key(&self, k: Key) -> Obj {
        match k {
            Key::Name(n) => V::Name(n),
            Key::Int(i) => V::Int(i),
            Key::Real(r) => V::Real(f64::from_bits(r)),
            Key::Bool(b) => V::Bool(b),
            Key::Ptr(_) => V::Null,
        }
        .into()
    }

    fn look(&self, k: Key) -> Option<(Rc<Dict>, Obj)> {
        self.dicts.iter().rev().find_map(|d| d.get(k).map(|v| (d.clone(), v)))
    }

    /// What was put on the stack since the last mark, which goes too.
    fn marked(&mut self) -> R<Vec<Obj>> {
        let at = self.stack.iter().rposition(|o| matches!(o.v, V::Mark)).ok_or(E::Err("unmatchedmark"))?;
        let v = self.stack.split_off(at + 1);
        self.stack.pop();
        Ok(v)
    }

    // Running

    fn exec(&mut self, o: Obj) -> R {
        self.steps += 1;
        if self.stack.len() > 1_000_000 || HELD.get() > MOST || self.steps % 4096 == 0 && (self.began.elapsed() > LONGEST || self.much()) {
            return Err(E::Over);
        }
        if !o.x {
            self.stack.push(o);
            return Ok(());
        }
        match o.v {
            V::Name(n) => match self.look(Key::Name(n)) {
                Some((_, v)) => {
                    let r = self.exec(v);
                    if self.wrong.is_empty() && matches!(r, Err(E::Err(_))) {
                        self.wrong = self.names[n as usize].to_string();
                    }
                    r
                }
                None => {
                    self.wrong = self.names[n as usize].to_string();
                    self.failing = true;
                    Err(E::Err("undefined"))
                }
            },
            V::Op(i) => self.call(i),
            V::Arr(a) => self.run(&a),
            V::Str(s) => self.run_file(File::new(s.vec())),
            V::File(f) => self.run_file(f),
            V::Null => Ok(()),
            _ => {
                self.stack.push(o);
                Ok(())
            }
        }
    }

    fn call(&mut self, i: usize) -> R {
        self.taken.clear();
        (self.failing, self.sought) = (false, None);
        let r = self.ops[i].1(self);
        // (Not when it failed inside a procedure the operator ran.)
        if matches!(r, Err(E::Err(_))) && !self.failing {
            self.failing = true;
            self.wrong = match self.sought {
                Some(n) if matches!(r, Err(E::Err("undefined"))) => format!("{} (no {})", self.ops[i].0, self.names[n as usize]),
                _ => self.ops[i].0.to_string(),
            };
            while let Some(o) = self.taken.pop() {
                self.stack.push(o);
            }
        }
        r
    }

    fn deeper(&mut self, work: impl FnOnce(&mut Ps) -> R) -> R {
        if self.depth > 400 {
            return Err(E::Err("execstackoverflow"));
        }
        self.depth += 1;
        let r = work(self);
        self.depth -= 1;
        r
    }

    fn run(&mut self, a: &Slice<Obj>) -> R {
        self.deeper(|p| {
            for i in 0..a.len {
                let o = a.get(i)?;
                // A procedure inside a procedure is a value until something runs it.
                if matches!(o.v, V::Arr(_)) { p.stack.push(o) } else { p.exec(o)? }
            }
            Ok(())
        })
    }

    fn run_file(&mut self, f: Rc<File>) -> R {
        self.files.push(f.clone());
        let r = self.deeper(|p| {
            while !f.shut.get() {
                match p.token(&f)? {
                    None => break,
                    Some(o) if matches!(o.v, V::Arr(_)) => p.stack.push(o),
                    Some(o) => p.exec(o)?,
                }
            }
            Ok(())
        });
        if r.is_ok() {
            f.close();
        }
        self.files.pop();
        r
    }

    /// Runs a loop's body: whether to go on.
    fn round(&mut self, body: &Obj) -> R<bool> {
        match self.exec(body.clone()) {
            Err(E::Exit) => Ok(false),
            r => r.map(|_| true),
        }
    }

    // Reading the program

    fn token(&mut self, f: &Rc<File>) -> R<Option<Obj>> {
        self.fill(f)?;
        let d = f.data.borrow().clone();
        let mut at = f.pos.get();
        let r = self.scan(&d, &mut at, 0);
        f.pos.set(at);
        r
    }

    fn scan(&mut self, b: &[u8], at: &mut usize, deep: usize) -> R<Option<Obj>> {
        loop {
            match b.get(*at) {
                None => return Ok(None),
                Some(b'%') => *at += b[*at..].iter().position(|c| matches!(c, 10 | 13)).unwrap_or(b.len() - *at),
                Some(c) if white(*c) => *at += 1,
                _ => break,
            }
        }
        let start = *at;
        *at += 1;
        let next = b.get(*at).copied();
        let two = |p: &mut Ps, at: &mut usize, s: &str| {
            *at += 1;
            Ok(Some(Obj { v: V::Name(p.name(s)), x: true }))
        };
        match b[start] {
            b'(' => return Ok(Some(V::Str(Slice::new(string(b, at)?)).into())),
            b'<' if next == Some(b'<') => return two(self, at, "<<"),
            b'>' if next == Some(b'>') => return two(self, at, ">>"),
            b'<' if next == Some(b'~') => {
                *at += 1;
                let (v, used) = a85(&b[*at..]);
                *at += used;
                return Ok(Some(V::Str(Slice::new(v)).into()));
            }
            b'<' => {
                let (v, used) = hex(&b[*at..]);
                *at += used;
                return Ok(Some(V::Str(Slice::new(v)).into()));
            }
            c @ (b'[' | b']') => return Ok(Some(Obj { v: V::Name(self.name(if c == b'[' { "[" } else { "]" })), x: true })),
            b'{' => {
                if deep > 200 {
                    return Err(SYNTAX);
                }
                let mut v = vec![];
                loop {
                    // The end of this one, or something in it.
                    let mut to = *at;
                    while let Some(c) = b.get(to) {
                        match c {
                            b'%' => to += b[to..].iter().position(|c| matches!(c, 10 | 13)).unwrap_or(b.len() - to),
                            c if white(*c) => to += 1,
                            _ => break,
                        }
                    }
                    *at = to;
                    if b.get(to) == Some(&b'}') {
                        *at += 1;
                        return Ok(Some(Obj { v: V::Arr(Slice::new(v)), x: true }));
                    }
                    v.push(self.scan(b, at, deep + 1)?.ok_or(SYNTAX)?);
                }
            }
            b')' | b'>' | b'}' => return Err(SYNTAX),
            _ => {}
        }
        let slashes = if b[start] == b'/' { 1 + (next == Some(b'/')) as usize } else { 0 };
        let from = start + slashes;
        *at = from + b[from..].iter().position(|c| white(*c) || special(*c)).unwrap_or(b.len() - from);
        let word = &b[from..*at];
        // The one blank after a word belongs to it: data may follow.
        if b.get(*at).is_some_and(|c| white(*c)) {
            *at += if b[*at..].starts_with(b"\r\n") { 2 } else { 1 };
        }
        if slashes == 0 {
            if let Some(n) = number(word) {
                return Ok(Some(n.into()));
            }
        }
        let n = self.name_of(word);
        Ok(Some(match slashes {
            2 => {
                self.wrong = self.names[n as usize].to_string();
                self.look(Key::Name(n)).ok_or(E::Err("undefined"))?.1
            }
            s => Obj { v: V::Name(n), x: s == 0 },
        }))
    }

    // Files

    /// Decodes a filter's source when it is first read.
    fn fill(&mut self, f: &Rc<File>) -> R {
        let Some((from, how)) = f.from.borrow_mut().take() else { return Ok(()) };
        let out = match from.v {
            V::File(s) => {
                self.fill(&s)?;
                let d = s.data.borrow().clone();
                let at = s.pos.get().min(d.len());
                let (out, used) = decode(&how, &d[at..]);
                s.pos.set(at + used);
                out
            }
            V::Str(s) => decode(&how, &s.vec()).0,
            V::Arr(_) => decode(&how, &self.pull(&from, usize::MAX, Some(&how))?).0,
            _ => return Err(TYPE),
        };
        *f.data.borrow_mut() = Rc::new(out);
        Ok(())
    }

    /// `need` bytes from a file, a string (over and over) or a procedure.
    fn pull(&mut self, from: &Obj, need: usize, how: Option<&Filter>) -> R<Vec<u8>> {
        match &from.v {
            V::File(f) => {
                self.fill(f)?;
                Ok(f.take(need))
            }
            V::Str(s) => {
                let s = s.vec();
                Ok(if s.is_empty() { s } else { s.iter().copied().cycle().take(need).collect() })
            }
            V::Arr(_) => {
                let mut out = vec![];
                while out.len() < need {
                    self.exec(Obj { v: from.v.clone(), x: true })?;
                    let s = self.str()?.vec();
                    out.extend(&s);
                    let ends = match how {
                        Some(Filter::Hex) => s.contains(&b'>'),
                        Some(Filter::A85) => s.contains(&b'~'),
                        _ => false,
                    };
                    if s.is_empty() || ends {
                        break;
                    }
                }
                out.truncate(need);
                Ok(out)
            }
            _ => Err(TYPE),
        }
    }

    fn filter(&mut self) -> R {
        let n = self.sym()?;
        let name = self.names[n as usize].to_string();
        let mut top = self.pop()?;
        let how = if name == "SubFileDecode" {
            let (n, s) = match &top.v {
                V::Dict(d) => {
                    let d = d.clone();
                    let s = self.at(&d, "EODString").and_then(|o| if let V::Str(s) = o.v { Some(s.vec()) } else { None }).unwrap_or_default();
                    (self.at(&d, "EODCount").and_then(|o| num(&o).ok()).unwrap_or(0.0) as usize, s)
                }
                V::Str(s) => (self.count()?, s.vec()),
                _ => return Err(TYPE),
            };
            top = self.pop()?;
            Filter::Sub(n, s)
        } else {
            let d = match &top.v {
                V::Dict(d) => Some(d.clone()),
                _ => None,
            };
            if d.is_some() {
                top = self.pop()?;
            }
            let mut set = |k: &str, or: i64| d.as_ref().and_then(|d| self.at(d, k)).and_then(|o| num(&o).ok()).map_or(or, |v| v as i64);
            let early = set("EarlyChange", 1) != 0;
            let guess = (set("Predictor", 1), set("Colors", 1).clamp(1, 60) as usize, set("BitsPerComponent", 8).clamp(1, 16) as usize, set("Columns", 1).max(1) as usize);
            if name == "ReusableStreamDecode" {
                // Read at once, through the filters it names.
                let list = d.as_ref().and_then(|d| self.at(d, "Filter"));
                let list = match list.map(|o| o.v) {
                    Some(V::Arr(a)) => a.vec(),
                    Some(v @ V::Name(_)) => vec![v.into()],
                    _ => vec![],
                };
                self.stack.push(top);
                for f in list {
                    self.stack.push(f);
                    self.filter()?;
                }
                let from = self.pop()?;
                let all = self.pull(&from, if let V::Str(s) = &from.v { s.len } else { usize::MAX }, None)?;
                self.push(V::File(File::new(all)));
                return Ok(());
            }
            match name.as_str() {
                "ASCIIHexDecode" => Filter::Hex,
                "ASCII85Decode" => Filter::A85,
                "LZWDecode" => Filter::Lzw(early, guess),
                "FlateDecode" => Filter::Flate(guess),
                "RunLengthDecode" => Filter::Run,
                "DCTDecode" => Filter::Jpeg,
                _ => return Err(E::Err("undefined")),
            }
        };
        self.push(V::File(Rc::new(File { from: RefCell::new(Some((top, how))), ..Default::default() })));
        Ok(())
    }

    fn eexec(&mut self) -> R {
        let from = match self.pop()?.v {
            V::File(f) => f,
            V::Str(s) => File::new(s.vec()),
            _ => return Err(TYPE),
        };
        self.fill(&from)?;
        let d = from.data.borrow().clone();
        let start = from.pos.get() + d[from.pos.get().min(d.len())..].iter().take_while(|c| white(**c)).count();
        let hex = d.get(start..start + 4).is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit));
        let raw = if hex {
            let digits: Vec<u8> = d[start..].iter().filter_map(|c| (*c as char).to_digit(16).map(|v| v as u8)).collect();
            digits.as_chunks::<2>().0.iter().map(|[a, b]| a << 4 | b).collect()
        } else {
            d[start.min(d.len())..].to_vec()
        };
        let plain = decrypt(&raw, 55665, 4);
        let f = Rc::new(File { data: RefCell::new(Rc::new(plain)), eexec: Some((from, start, hex)), ..Default::default() });
        self.dicts.push(self.system.clone());
        let r = self.run_file(f);
        self.dicts.pop();
        r
    }

    /// The equality of `eq`.
    fn same(&mut self, a: &Obj, b: &Obj) -> bool {
        match (&a.v, &b.v) {
            (V::Null, V::Null) | (V::Mark, V::Mark) => true,
            (V::Bool(a), V::Bool(b)) => a == b,
            (V::Int(a), V::Int(b)) => a == b,
            (V::Int(_) | V::Real(_), V::Int(_) | V::Real(_)) => num(a) == num(b),
            (V::Str(x), V::Str(y)) => x.vec() == y.vec(),
            (V::Str(_) | V::Name(_), V::Str(_) | V::Name(_)) => self.as_name(a) == self.as_name(b),
            (V::Arr(a), V::Arr(b)) => Rc::ptr_eq(&a.data, &b.data) && a.at == b.at && a.len == b.len,
            (V::Dict(a), V::Dict(b)) => Rc::ptr_eq(a, b),
            (V::File(a), V::File(b)) => Rc::ptr_eq(a, b),
            (V::Op(a), V::Op(b)) => a == b,
            _ => false,
        }
    }

    fn less(&mut self) -> R<std::cmp::Ordering> {
        let (b, a) = (self.pop()?, self.pop()?);
        match (&a.v, &b.v) {
            (V::Str(a), V::Str(b)) => Ok(a.vec().cmp(&b.vec())),
            _ => num(&a)?.partial_cmp(&num(&b)?).ok_or(RANGE),
        }
    }

    /// Two numbers in, one out: whole when both are and it fits.
    fn sum(&mut self, whole: fn(i64, i64) -> Option<i64>, real: fn(f64, f64) -> f64) -> R {
        let (b, a) = (self.pop()?, self.pop()?);
        let v = match (&a.v, &b.v) {
            (V::Int(a), V::Int(b)) => whole(*a, *b).map(V::Int),
            _ => None,
        };
        let v = v.map_or_else(|| Ok(V::Real(real(num(&a)?, num(&b)?))), Ok)?;
        self.push(v);
        Ok(())
    }

    fn real(&mut self, f: fn(f64) -> f64) -> R {
        let v = f(self.num()?);
        if !v.is_finite() {
            return Err(E::Err("undefinedresult"));
        }
        self.push(V::Real(v));
        Ok(())
    }

    /// Rounding of a kind; whole numbers stay as they are.
    fn even(&mut self, f: fn(f64) -> f64) -> R {
        let o = self.pop()?;
        let v = if let V::Real(r) = o.v { V::Real(f(r)) } else { V::Int(num(&o)? as i64) };
        self.push(v);
        Ok(())
    }

    fn logic(&mut self, b: fn(bool, bool) -> bool, i: fn(i64, i64) -> i64) -> R {
        let v = match (self.pop()?.v, self.pop()?.v) {
            (V::Bool(y), V::Bool(x)) => V::Bool(b(x, y)),
            (V::Int(y), V::Int(x)) => V::Int(i(x, y)),
            _ => return Err(TYPE),
        };
        self.push(v);
        Ok(())
    }

    /// Operators called by name are put in the procedure itself, whatever the names come to mean.
    fn bind(&mut self, a: &Slice<Obj>, deep: usize) {
        for i in 0..a.len {
            let Ok(o) = a.get(i) else { return };
            match &o.v {
                V::Name(n) if o.x => {
                    if let Some((_, op @ Obj { v: V::Op(_), .. })) = self.look(Key::Name(*n)) {
                        let _ = a.write(i, &[op]);
                    }
                }
                V::Arr(b) if o.x && deep < 100 => self.bind(b, deep + 1),
                _ => {}
            }
        }
    }

    fn show_text(&mut self, o: &Obj) -> Vec<u8> {
        match &o.v {
            V::Bool(b) => b.to_string().into_bytes(),
            V::Int(i) => i.to_string().into_bytes(),
            V::Real(r) if *r == r.trunc() && r.abs() < 1e15 => format!("{r:.1}").into_bytes(),
            V::Real(r) => format!("{}", *r as f32).into_bytes(),
            V::Name(n) => self.names[*n as usize].chars().map(|c| c as u8).collect(),
            V::Op(i) => self.ops[*i].0.as_bytes().to_vec(),
            V::Str(s) => s.vec(),
            _ => b"--nostringval--".to_vec(),
        }
    }

    fn copy(&mut self) -> R {
        let to = self.pop()?;
        match to.v {
            V::Int(_) | V::Real(_) => {
                let n = num(&to)? as usize;
                let at = self.stack.len().checked_sub(n).ok_or(E::Err("stackunderflow"))?;
                self.stack.extend_from_within(at..);
            }
            V::Arr(to) => {
                let a = self.arr()?;
                to.write(0, &a.vec())?;
                self.push(V::Arr(to.part(0, a.len)?));
            }
            V::Str(to) => {
                let a = self.str()?;
                to.write(0, &a.vec())?;
                self.push(V::Str(to.part(0, a.len)?));
            }
            V::Dict(to) => {
                let a = self.dict()?;
                a.all().into_iter().for_each(|(k, v)| to.put(k, v));
                self.push(V::Dict(to));
            }
            _ => return Err(TYPE),
        }
        Ok(())
    }

    fn forall(&mut self) -> R {
        let (body, over) = (self.pop()?, self.pop()?);
        match over.v {
            V::Arr(a) => {
                for i in 0..a.len {
                    self.stack.push(a.get(i)?);
                    if !self.round(&body)? {
                        break;
                    }
                }
            }
            V::Str(s) => {
                for c in s.vec() {
                    self.push(V::Int(c as i64));
                    if !self.round(&body)? {
                        break;
                    }
                }
            }
            V::Dict(d) => {
                for (k, v) in d.all() {
                    let k = self.from_key(k);
                    self.stack.extend([k, v]);
                    if !self.round(&body)? {
                        break;
                    }
                }
            }
            _ => return Err(TYPE),
        }
        Ok(())
    }

    fn for_(&mut self) -> R {
        let body = self.pop()?;
        let (to, step, from) = (self.pop()?, self.pop()?, self.pop()?);
        let whole = matches!((&from.v, &step.v), (V::Int(_), V::Int(_)));
        let (to, step, from) = (num(&to)?, num(&step)?, num(&from)?);
        let mut i = 0u64;
        loop {
            let v = from + step * i as f64;
            if if step >= 0.0 { v > to } else { v < to } {
                return Ok(());
            }
            self.push(if whole { V::Int(v as i64) } else { V::Real(v) });
            if !self.round(&body)? {
                return Ok(());
            }
            i += 1;
            // Steps of nothing.
            if i > 100_000_000 {
                return Err(E::Quit);
            }
        }
    }

    fn get(&mut self) -> R {
        let (k, from) = (self.pop()?, self.pop()?);
        let i = || num(&k).ok().filter(|i| *i >= 0.0).map(|i| i as usize).ok_or(RANGE);
        let v = match &from.v {
            V::Arr(a) => a.get(i()?)?,
            V::Str(s) => V::Int(s.get(i()?)? as i64).into(),
            V::Dict(d) => {
                let k = self.as_key(&k)?;
                d.get(k).ok_or(E::Err("undefined"))?
            }
            _ => return Err(TYPE),
        };
        self.stack.push(v);
        Ok(())
    }

    fn put(&mut self) -> R {
        let (v, k, to) = (self.pop()?, self.pop()?, self.pop()?);
        let i = || num(&k).ok().filter(|i| *i >= 0.0).map(|i| i as usize).ok_or(RANGE);
        match &to.v {
            V::Arr(a) => a.write(i()?, &[v]),
            V::Str(s) => s.write(i()?, &[num(&v)? as i64 as u8]),
            V::Dict(d) => {
                let k = self.as_key(&k)?;
                d.put(k, v);
                Ok(())
            }
            _ => Err(TYPE),
        }
    }

    fn search(&mut self, anchored: bool) -> R {
        let (what, s) = (self.str()?, self.str()?);
        let (w, b) = (what.vec(), s.vec());
        let at = if anchored { b.starts_with(&w).then_some(0) } else if w.is_empty() { Some(0) } else { b.windows(w.len()).position(|x| x == w) };
        match at {
            Some(at) => {
                self.push(V::Str(s.part(at + w.len(), b.len() - at - w.len())?));
                self.push(V::Str(s.part(at, w.len())?));
                if !anchored {
                    self.push(V::Str(s.part(0, at)?));
                }
            }
            None => self.push(V::Str(s)),
        }
        self.push(V::Bool(at.is_some()));
        Ok(())
    }

    fn token_op(&mut self) -> R {
        match self.pop()?.v {
            V::File(f) => match self.token(&f)? {
                Some(o) => {
                    self.stack.push(o);
                    self.push(V::Bool(true));
                }
                None => self.push(V::Bool(false)),
            },
            V::Str(s) => {
                let b = s.vec();
                let mut at = 0;
                match self.scan(&b, &mut at, 0)? {
                    Some(o) => {
                        self.push(V::Str(s.part(at, b.len() - at)?));
                        self.stack.push(o);
                        self.push(V::Bool(true));
                    }
                    None => self.push(V::Bool(false)),
                }
            }
            _ => return Err(TYPE),
        }
        Ok(())
    }

    /// Bytes read into a string, and whether it is full.
    fn read_into(&mut self, hexed: bool) -> R {
        let (s, f) = (self.str()?, self.file()?);
        self.fill(&f)?;
        let got = if hexed {
            let d = f.data.borrow().clone();
            let (mut at, mut out, mut half) = (f.pos.get(), Vec::with_capacity(s.len), None);
            while out.len() < s.len && at < d.len() {
                if let Some(v) = (d[at] as char).to_digit(16) {
                    match half.take() {
                        Some(h) => out.push((h << 4 | v) as u8),
                        None => half = Some(v),
                    }
                }
                at += 1;
            }
            f.pos.set(at);
            out
        } else {
            f.take(s.len)
        };
        s.write(0, &got)?;
        self.push(V::Str(s.part(0, got.len())?));
        self.push(V::Bool(got.len() == s.len));
        Ok(())
    }

    fn readline(&mut self) -> R {
        let (s, f) = (self.str()?, self.file()?);
        self.fill(&f)?;
        let d = f.data.borrow().clone();
        let rest = &d[f.pos.get().min(d.len())..];
        let end = rest.iter().position(|c| matches!(c, 10 | 13));
        let line = &rest[..end.unwrap_or(rest.len())];
        f.pos.set(f.pos.get() + line.len() + end.map_or(0, |e| if rest[e..].starts_with(b"\r\n") { 2 } else { 1 }));
        s.write(0, line)?;
        self.push(V::Str(s.part(0, line.len())?));
        self.push(V::Bool(end.is_some()));
        Ok(())
    }

    fn find_resource(&mut self) -> R {
        let (kind, n) = (self.sym()?, self.pop()?);
        if &*self.names[kind as usize] == "Font" {
            self.stack.push(n);
            return self.find_font();
        }
        let k = self.as_key(&n)?;
        match self.resources.get(&kind).and_then(|d| d.get(k)) {
            Some(v) => self.stack.push(v),
            // The names of the categories themselves, and the colour spaces every printer has.
            None if ["Category", "ColorSpaceFamily", "FilterDecode", "ColorRendering"].contains(&&*self.names[kind as usize]) => {
                self.push(V::Dict(Default::default()));
            }
            None => return Err(E::Err("undefinedresource")),
        }
        Ok(())
    }
}

fn num(o: &Obj) -> R<f64> {
    match o.v {
        V::Int(i) => Ok(i as f64),
        V::Real(r) => Ok(r),
        _ => Err(TYPE),
    }
}

fn number(w: &[u8]) -> Option<V> {
    let s = std::str::from_utf8(w).ok()?;
    if !s.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c)) {
        return None;
    }
    if let Ok(i) = s.parse::<i64>() {
        return Some(V::Int(i));
    }
    if let Some((base, digits)) = s.split_once('#') {
        return i64::from_str_radix(digits, base.parse().ok().filter(|b| (2..=36).contains(b))?).ok().map(V::Int);
    }
    s.bytes().all(|c| c.is_ascii_digit() || b"+-.eE".contains(&c)).then(|| s.parse::<f64>().ok().filter(|v| v.is_finite()).map(V::Real)).flatten()
}

/// The string after its opening bracket.
fn string(b: &[u8], at: &mut usize) -> R<Vec<u8>> {
    let (mut out, mut deep) = (vec![], 1);
    while let Some(&c) = b.get(*at) {
        *at += 1;
        match c {
            b'(' => deep += 1,
            b')' => {
                deep -= 1;
                if deep == 0 {
                    return Ok(out);
                }
            }
            b'\\' => {
                let c = *b.get(*at).ok_or(SYNTAX)?;
                *at += 1;
                match c {
                    b'n' => out.push(10),
                    b'r' => out.push(13),
                    b't' => out.push(9),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'0'..=b'7' => {
                        let mut v = (c - b'0') as u32;
                        for _ in 0..2 {
                            if let Some(d @ b'0'..=b'7') = b.get(*at) {
                                v = v * 8 + (d - b'0') as u32;
                                *at += 1;
                            }
                        }
                        out.push(v as u8);
                    }
                    10 => {}
                    13 => *at += (b.get(*at) == Some(&10)) as usize,
                    c => out.push(c),
                }
                continue;
            }
            // Any line end is one.
            13 => {
                *at += (b.get(*at) == Some(&10)) as usize;
                out.push(10);
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    Err(SYNTAX)
}

/// Decrypts a font's part or glyph; the first `skip` bytes are noise.
fn decrypt(b: &[u8], mut key: u16, skip: usize) -> Vec<u8> {
    let mut out: Vec<u8> = b
        .iter()
        .map(|c| {
            let v = c ^ (key >> 8) as u8;
            key = (*c as u16).wrapping_add(key).wrapping_mul(52845).wrapping_add(22719);
            v
        })
        .collect();
    out.drain(..skip.min(out.len()));
    out
}

// Decoders: the bytes, and how many of the source they took, end marks included.

fn hex(b: &[u8]) -> (Vec<u8>, usize) {
    let end = b.iter().position(|c| *c == b'>');
    let mut digits: Vec<u8> = b[..end.unwrap_or(b.len())].iter().filter_map(|c| (*c as char).to_digit(16).map(|v| v as u8)).collect();
    if digits.len() % 2 == 1 {
        digits.push(0);
    }
    (digits.as_chunks::<2>().0.iter().map(|[a, b]| a << 4 | b).collect(), end.map_or(b.len(), |e| e + 1))
}

fn a85(b: &[u8]) -> (Vec<u8>, usize) {
    let (mut out, mut group, mut n) = (Vec::with_capacity(b.len() / 5 * 4), 0u32, 0);
    let mut used = b.len();
    for (i, c) in b.iter().enumerate() {
        match c {
            b'z' if n == 0 => out.extend([0; 4]),
            b'!'..=b'u' => {
                group = group.wrapping_mul(85).wrapping_add((c - b'!') as u32);
                n += 1;
                if n == 5 {
                    out.extend(group.to_be_bytes());
                    (group, n) = (0, 0);
                }
            }
            b'~' => {
                used = i + 1 + b[i + 1..].iter().position(|c| *c == b'>').map_or(0, |e| e + 1);
                break;
            }
            _ => {}
        }
    }
    if n > 1 {
        for _ in n..5 {
            group = group.wrapping_mul(85).wrapping_add(84);
        }
        out.extend(&group.to_be_bytes()[..n - 1]);
    }
    (out, used)
}

fn run_length(b: &[u8]) -> (Vec<u8>, usize) {
    let (mut out, mut at) = (vec![], 0);
    while let Some(&n) = b.get(at) {
        at += 1;
        match n {
            128 => break,
            0..=127 => {
                let to = (at + n as usize + 1).min(b.len());
                out.extend(&b[at..to]);
                at = to;
            }
            _ => {
                let Some(c) = b.get(at) else { break };
                out.extend(std::iter::repeat_n(*c, 257 - n as usize));
                at += 1;
            }
        }
    }
    (out, at)
}

/// How long the JPEG at the start of `b` is.
fn jpeg_length(b: &[u8]) -> usize {
    let mut at = 2;
    while at + 1 < b.len() {
        match (b[at], b[at + 1]) {
            (0xFF, 0xD9) => return at + 2,
            // Data, or marks without a length.
            (0xFF, 0x00 | 0x01 | 0xD0..=0xD8) => at += 2,
            (0xFF, 0xFF) | (..=0xFE, _) => at += 1,
            _ => at += 2 + b.get(at + 2..at + 4).map_or(b.len(), |l| u16::from_be_bytes([l[0], l[1]]) as usize),
        }
    }
    b.len()
}

fn unguess(b: Vec<u8>, (how, colours, bits, columns): Predictor) -> Vec<u8> {
    let (px, row) = ((colours * bits).div_ceil(8), (colours * bits * columns).div_ceil(8));
    match how {
        2 if bits == 8 => {
            let mut b = b;
            for r in b.chunks_mut(row) {
                for i in px..r.len() {
                    r[i] = r[i].wrapping_add(r[i - px]);
                }
            }
            b
        }
        10.. => {
            let mut out: Vec<u8> = Vec::with_capacity(b.len());
            let mut above = vec![0; row];
            for r in b.chunks(row + 1) {
                let mut line = r[1..].to_vec();
                for i in 0..line.len() {
                    let (a, b) = (if i >= px { line[i - px] } else { 0 }, above[i]);
                    let c = if i >= px { above[i - px] } else { 0 };
                    let add = match r[0] {
                        1 => a,
                        2 => b,
                        3 => ((a as u16 + b as u16) / 2) as u8,
                        4 => {
                            let p = a as i16 + b as i16 - c as i16;
                            let off = |v: u8| (p - v as i16).abs();
                            if off(a) <= off(b) && off(a) <= off(c) { a } else if off(b) <= off(c) { b } else { c }
                        }
                        _ => 0,
                    };
                    line[i] = line[i].wrapping_add(add);
                }
                out.extend(&line);
                above[..line.len()].copy_from_slice(&line);
            }
            out
        }
        _ => b,
    }
}

fn decode(how: &Filter, b: &[u8]) -> (Vec<u8>, usize) {
    match how {
        Filter::Hex => hex(b),
        Filter::A85 => a85(b),
        Filter::Run => run_length(b),
        Filter::Lzw(early, guess) => {
            use weezl::{BitOrder, decode::Decoder};
            let mut d = if *early { Decoder::with_tiff_size_switch(BitOrder::Msb, 8) } else { Decoder::new(BitOrder::Msb, 8) };
            let mut out = vec![];
            let used = d.into_vec(&mut out).decode_all(b).consumed_in;
            (unguess(out, *guess), used)
        }
        Filter::Flate(guess) => {
            let mut d = flate2::Decompress::new(true);
            let mut out: Vec<u8> = Vec::with_capacity(b.len() * 4 + 1024);
            loop {
                let before = (d.total_in(), out.len());
                let r = d.decompress_vec(&b[d.total_in() as usize..], &mut out, flate2::FlushDecompress::None);
                if !matches!(r, Ok(flate2::Status::Ok | flate2::Status::BufError)) || (out.len() < out.capacity() && before == (d.total_in(), out.len())) {
                    break;
                }
                out.reserve(out.len().max(1024));
            }
            (unguess(out, *guess), d.total_in() as usize)
        }
        Filter::Jpeg => {
            let used = jpeg_length(b);
            let img = image::load_from_memory_with_format(&b[..used], image::ImageFormat::Jpeg);
            (img.map(|i| if i.color().has_color() { i.into_rgb8().into_raw() } else { i.into_luma8().into_raw() }).unwrap_or_default(), used)
        }
        // No count and no end: all there is.
        Filter::Sub(0, end) if end.is_empty() => (b.to_vec(), b.len()),
        Filter::Sub(n, end) if end.is_empty() => (b[..(*n).min(b.len())].to_vec(), (*n).min(b.len())),
        Filter::Sub(n, end) => {
            let mut at = 0;
            // That many times over, and up to the next one.
            for left in (0..=*n).rev() {
                let Some(i) = b[at..].windows(end.len()).position(|w| w == end) else { return (b.to_vec(), b.len()) };
                if left == 0 || *n > 0 && left == 1 {
                    let data = if *n > 0 { at + i + end.len() } else { at + i };
                    return (b[..data].to_vec(), at + i + end.len());
                }
                at += i + end.len();
            }
            (b.to_vec(), b.len())
        }
    }
}

const LANGUAGE: &[(&str, F)] = &[
    // The stack
    ("pop", |p| p.pop().map(drop)),
    ("exch", |p| {
        let (b, a) = (p.pop()?, p.pop()?);
        p.stack.extend([b, a]);
        Ok(())
    }),
    ("dup", |p| {
        let o = p.stack.last().cloned().ok_or(E::Err("stackunderflow"))?;
        p.stack.push(o);
        Ok(())
    }),
    ("copy", Ps::copy),
    ("index", |p| {
        let n = p.count()?;
        let o = p.stack.len().checked_sub(n + 1).map(|i| p.stack[i].clone()).ok_or(E::Err("stackunderflow"))?;
        p.stack.push(o);
        Ok(())
    }),
    ("roll", |p| {
        let (by, n) = (p.int()?, p.count()?);
        let at = p.stack.len().checked_sub(n).ok_or(E::Err("stackunderflow"))?;
        if n > 0 {
            p.stack[at..].rotate_right(by.rem_euclid(n as i64) as usize);
        }
        Ok(())
    }),
    ("clear", |p| {
        p.stack.clear();
        Ok(())
    }),
    ("count", |p| {
        let n = p.stack.len() as i64;
        p.push(V::Int(n));
        Ok(())
    }),
    ("cleartomark", |p| p.marked().map(drop)),
    ("counttomark", |p| {
        let n = p.stack.iter().rev().position(|o| matches!(o.v, V::Mark)).ok_or(E::Err("unmatchedmark"))?;
        p.push(V::Int(n as i64));
        Ok(())
    }),
    // Numbers
    ("add", |p| p.sum(i64::checked_add, |a, b| a + b)),
    ("sub", |p| p.sum(i64::checked_sub, |a, b| a - b)),
    ("mul", |p| p.sum(i64::checked_mul, |a, b| a * b)),
    ("div", |p| {
        let (b, a) = (p.num()?, p.num()?);
        if b == 0.0 {
            return Err(E::Err("undefinedresult"));
        }
        p.push(V::Real(a / b));
        Ok(())
    }),
    ("idiv", |p| {
        let (b, a) = (p.int()?, p.int()?);
        p.push(V::Int(a.checked_div(b).ok_or(E::Err("undefinedresult"))?));
        Ok(())
    }),
    ("mod", |p| {
        let (b, a) = (p.int()?, p.int()?);
        p.push(V::Int(a.checked_rem(b).ok_or(E::Err("undefinedresult"))?));
        Ok(())
    }),
    ("neg", |p| {
        p.push(V::Int(-1));
        p.sum(i64::checked_mul, |a, b| a * b)
    }),
    ("min", |p| {
        let (b, a) = (p.pop()?, p.pop()?);
        p.stack.push(if num(&b)? < num(&a)? { b } else { a });
        Ok(())
    }),
    ("max", |p| {
        let (b, a) = (p.pop()?, p.pop()?);
        p.stack.push(if num(&b)? > num(&a)? { b } else { a });
        Ok(())
    }),
    ("abs", |p| {
        let o = p.pop()?;
        let v = if let V::Int(i) = o.v { V::Int(i.saturating_abs()) } else { V::Real(num(&o)?.abs()) };
        p.push(v);
        Ok(())
    }),
    ("ceiling", |p| p.even(f64::ceil)),
    ("floor", |p| p.even(f64::floor)),
    ("round", |p| p.even(|v| (v + 0.5).floor())),
    ("truncate", |p| p.even(f64::trunc)),
    ("sqrt", |p| p.real(f64::sqrt)),
    ("sin", |p| p.real(|v| v.to_radians().sin())),
    ("cos", |p| p.real(|v| v.to_radians().cos())),
    ("ln", |p| p.real(f64::ln)),
    ("log", |p| p.real(f64::log10)),
    ("atan", |p| {
        let (b, a) = (p.num()?, p.num()?);
        p.push(V::Real(a.atan2(b).to_degrees().rem_euclid(360.0)));
        Ok(())
    }),
    ("exp", |p| {
        let (b, a) = (p.num()?, p.num()?);
        p.push(V::Real(a));
        p.taken.clear();
        p.pop()?;
        let v = a.powf(b);
        if !v.is_finite() {
            return Err(E::Err("undefinedresult"));
        }
        p.push(V::Real(v));
        Ok(())
    }),
    ("rand", |p| {
        p.seed = p.seed * 16807 % 0x7FFF_FFFF;
        p.push(V::Int(p.seed));
        Ok(())
    }),
    ("srand", |p| {
        p.seed = p.int()?.rem_euclid(0x7FFF_FFFE) + 1;
        Ok(())
    }),
    ("rrand", |p| {
        p.push(V::Int(p.seed));
        Ok(())
    }),
    // Comparing
    ("eq", |p| {
        let (b, a) = (p.pop()?, p.pop()?);
        let v = p.same(&a, &b);
        p.push(V::Bool(v));
        Ok(())
    }),
    ("ne", |p| {
        let (b, a) = (p.pop()?, p.pop()?);
        let v = p.same(&a, &b);
        p.push(V::Bool(!v));
        Ok(())
    }),
    ("gt", |p| p.less().map(|o| p.push(V::Bool(o.is_gt())))),
    ("ge", |p| p.less().map(|o| p.push(V::Bool(o.is_ge())))),
    ("lt", |p| p.less().map(|o| p.push(V::Bool(o.is_lt())))),
    ("le", |p| p.less().map(|o| p.push(V::Bool(o.is_le())))),
    ("and", |p| p.logic(|a, b| a & b, |a, b| a & b)),
    ("or", |p| p.logic(|a, b| a | b, |a, b| a | b)),
    ("xor", |p| p.logic(|a, b| a ^ b, |a, b| a ^ b)),
    ("not", |p| {
        let v = match p.pop()?.v {
            V::Bool(b) => V::Bool(!b),
            V::Int(i) => V::Int(!i),
            _ => return Err(TYPE),
        };
        p.push(v);
        Ok(())
    }),
    ("bitshift", |p| {
        let (by, v) = (p.int()?, p.int()? as i32 as u32);
        let v = if by >= 0 { v.checked_shl(by as u32) } else { v.checked_shr(-by as u32) }.unwrap_or(0);
        p.push(V::Int(v as i32 as i64));
        Ok(())
    }),
    // Control
    ("exec", |p| {
        let o = p.pop()?;
        p.exec(o)
    }),
    ("if", |p| {
        let (body, b) = (p.pop()?, p.bool()?);
        if b { p.exec(body) } else { Ok(()) }
    }),
    ("ifelse", |p| {
        let (no, yes, b) = (p.pop()?, p.pop()?, p.bool()?);
        p.exec(if b { yes } else { no })
    }),
    ("for", Ps::for_),
    ("repeat", |p| {
        let (body, n) = (p.pop()?, p.count()?);
        for _ in 0..n {
            if !p.round(&body)? {
                break;
            }
        }
        Ok(())
    }),
    ("loop", |p| {
        let body = p.pop()?;
        while p.round(&body)? {}
        Ok(())
    }),
    ("forall", Ps::forall),
    ("exit", |_| Err(E::Exit)),
    ("stop", |_| Err(E::Stop)),
    ("quit", |_| Err(E::Quit)),
    ("start", |_| Ok(())),
    ("stopped", |p| {
        let o = p.pop()?;
        let (files, depth) = (p.files.len(), p.depth);
        let r = p.exec(o);
        match r {
            Ok(()) => p.push(V::Bool(false)),
            Err(E::Err(what)) => {
                let (n, a, b) = (p.name(what), p.key("newerror"), p.key("errorname"));
                p.errors.put(a, V::Bool(true).into());
                p.errors.put(b, V::Name(n).into());
                p.push(V::Bool(true));
            }
            Err(E::Stop) => p.push(V::Bool(true)),
            _ => return r,
        }
        p.files.truncate(files);
        p.depth = depth;
        p.wrong.clear();
        Ok(())
    }),
    ("handleerror", |_| Ok(())),
    ("countexecstack", |p| {
        p.push(V::Int(p.depth as i64));
        Ok(())
    }),
    ("execstack", |p| {
        let a = p.arr()?;
        p.push(V::Arr(a.part(0, 0)?));
        Ok(())
    }),
    // Dictionaries
    ("dict", |p| {
        p.count()?;
        p.push(V::Dict(Default::default()));
        Ok(())
    }),
    ("begin", |p| {
        let d = p.dict()?;
        p.dicts.push(d);
        Ok(())
    }),
    ("end", |p| {
        if p.dicts.len() <= 3 {
            return Err(E::Err("dictstackunderflow"));
        }
        p.dicts.pop();
        Ok(())
    }),
    ("def", |p| {
        let (v, k) = (p.pop()?, p.pop()?);
        let k = p.as_key(&k)?;
        p.dicts[p.dicts.len() - 1].put(k, v);
        Ok(())
    }),
    ("load", |p| {
        let o = p.pop()?;
        let k = p.as_key(&o)?;
        let v = p.look(k).ok_or(E::Err("undefined"))?.1;
        p.stack.push(v);
        Ok(())
    }),
    ("store", |p| {
        let (v, k) = (p.pop()?, p.pop()?);
        let k = p.as_key(&k)?;
        p.look(k).map_or(p.dicts[p.dicts.len() - 1].clone(), |x| x.0).put(k, v);
        Ok(())
    }),
    ("known", |p| {
        let (k, d) = (p.pop()?, p.dict()?);
        let k = p.as_key(&k)?;
        p.push(V::Bool(d.get(k).is_some()));
        Ok(())
    }),
    ("where", |p| {
        let o = p.pop()?;
        let k = p.as_key(&o)?;
        let found = p.look(k);
        let b = found.is_some();
        if let Some((d, _)) = found {
            p.push(V::Dict(d));
        }
        p.push(V::Bool(b));
        Ok(())
    }),
    ("undef", |p| {
        let (k, d) = (p.pop()?, p.dict()?);
        let k = p.as_key(&k)?;
        d.cut(k);
        Ok(())
    }),
    ("currentdict", |p| {
        p.push(V::Dict(p.dicts[p.dicts.len() - 1].clone()));
        Ok(())
    }),
    ("countdictstack", |p| {
        p.push(V::Int(p.dicts.len() as i64));
        Ok(())
    }),
    ("cleardictstack", |p| {
        p.dicts.truncate(3);
        Ok(())
    }),
    ("dictstack", |p| {
        let a = p.arr()?;
        let v: Vec<Obj> = p.dicts.iter().map(|d| V::Dict(d.clone()).into()).collect();
        a.write(0, &v)?;
        p.push(V::Arr(a.part(0, v.len())?));
        Ok(())
    }),
    (">>", |p| {
        let v = p.marked()?;
        let d: Rc<Dict> = Default::default();
        for kv in v.chunks(2) {
            let [k, v] = kv else { return Err(RANGE) };
            let k = p.as_key(k)?;
            d.put(k, v.clone());
        }
        p.push(V::Dict(d));
        Ok(())
    }),
    ("maxlength", |p| {
        let n = p.dict()?.0.borrow().len();
        p.push(V::Int(n as i64 + 100));
        Ok(())
    }),
    // Arrays and strings
    ("]", |p| {
        let v = p.marked()?;
        p.push(V::Arr(Slice::new(v)));
        Ok(())
    }),
    ("array", |p| {
        let n = p.count()?;
        if n > 100_000_000 {
            return Err(E::Err("limitcheck"));
        }
        p.push(V::Arr(Slice::new(vec![V::Null.into(); n])));
        Ok(())
    }),
    ("packedarray", |p| {
        let n = p.count()?;
        let at = p.stack.len().checked_sub(n).ok_or(E::Err("stackunderflow"))?;
        let v = p.stack.split_off(at);
        p.push(V::Arr(Slice::new(v)));
        Ok(())
    }),
    ("setpacking", |p| p.bool().map(drop)),
    ("currentpacking", |p| {
        p.push(V::Bool(false));
        Ok(())
    }),
    ("aload", |p| {
        let a = p.arr()?;
        p.stack.extend(a.vec());
        p.push(V::Arr(a));
        Ok(())
    }),
    ("astore", |p| {
        let a = p.arr()?;
        let at = p.stack.len().checked_sub(a.len).ok_or(E::Err("stackunderflow"))?;
        a.write(0, &p.stack.split_off(at))?;
        p.push(V::Arr(a));
        Ok(())
    }),
    ("string", |p| {
        let n = p.count()?;
        if n > 1 << 30 {
            return Err(E::Err("limitcheck"));
        }
        p.push(V::Str(Slice::new(vec![0; n])));
        Ok(())
    }),
    ("length", |p| {
        let n = match p.pop()?.v {
            V::Arr(a) => a.len,
            V::Str(s) => s.len,
            V::Dict(d) => d.0.borrow().len(),
            V::Name(n) => p.names[n as usize].chars().count(),
            _ => return Err(TYPE),
        };
        p.push(V::Int(n as i64));
        Ok(())
    }),
    ("get", Ps::get),
    ("put", Ps::put),
    ("getinterval", |p| {
        let (n, at) = (p.count()?, p.count()?);
        let o = p.pop()?;
        let v = match &o.v {
            V::Arr(a) => V::Arr(a.part(at, n)?),
            V::Str(s) => V::Str(s.part(at, n)?),
            _ => return Err(TYPE),
        };
        p.stack.push(Obj { v, x: o.x });
        Ok(())
    }),
    ("putinterval", |p| {
        let (what, at, to) = (p.pop()?, p.count()?, p.pop()?);
        match (&to.v, &what.v) {
            (V::Arr(a), V::Arr(b)) => a.write(at, &b.vec()),
            (V::Str(a), V::Str(b)) => a.write(at, &b.vec()),
            _ => Err(TYPE),
        }
    }),
    ("search", |p| p.search(false)),
    ("anchorsearch", |p| p.search(true)),
    ("token", Ps::token_op),
    // Kinds
    ("type", |p| {
        let t = match p.pop()?.v {
            V::Null => "nulltype",
            V::Mark => "marktype",
            V::Bool(_) => "booleantype",
            V::Int(_) => "integertype",
            V::Real(_) => "realtype",
            V::Name(_) => "nametype",
            V::Str(_) => "stringtype",
            V::Arr(_) => "arraytype",
            V::Dict(_) => "dicttype",
            V::Op(_) => "operatortype",
            V::File(_) => "filetype",
            V::Save(_) => "savetype",
        };
        let n = p.name(t);
        p.stack.push(Obj { v: V::Name(n), x: true });
        Ok(())
    }),
    ("cvx", |p| {
        let o = p.pop()?;
        p.stack.push(Obj { v: o.v, x: true });
        Ok(())
    }),
    ("cvlit", |p| {
        let o = p.pop()?;
        p.stack.push(o.v.into());
        Ok(())
    }),
    ("xcheck", |p| {
        let o = p.pop()?;
        p.push(V::Bool(o.x));
        Ok(())
    }),
    ("cvn", |p| {
        let o = p.pop()?;
        let n = p.as_name(&o).ok_or(TYPE)?;
        p.stack.push(Obj { v: V::Name(n), x: o.x });
        Ok(())
    }),
    ("cvi", |p| {
        let o = p.pop()?;
        let v = if let V::Str(s) = &o.v { num(&number(s.vec().trim_ascii()).ok_or(SYNTAX)?.into())? } else { num(&o)? };
        p.push(V::Int(v as i64));
        Ok(())
    }),
    ("cvr", |p| {
        let o = p.pop()?;
        let v = if let V::Str(s) = &o.v { num(&number(s.vec().trim_ascii()).ok_or(SYNTAX)?.into())? } else { num(&o)? };
        p.push(V::Real(v));
        Ok(())
    }),
    ("cvs", |p| {
        let (s, o) = (p.str()?, p.pop()?);
        let t = p.show_text(&o);
        s.write(0, &t)?;
        p.push(V::Str(s.part(0, t.len())?));
        Ok(())
    }),
    ("cvrs", |p| {
        let (s, base, o) = (p.str()?, p.int()?, p.pop()?);
        let t = if base == 10 || !(2..=36).contains(&base) {
            p.show_text(&o)
        } else {
            let (mut v, mut t) = (num(&o)? as i64 as u32 as i64, vec![]);
            loop {
                t.push(b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"[(v % base) as usize]);
                v /= base;
                if v == 0 {
                    break;
                }
            }
            t.reverse();
            t
        };
        s.write(0, &t)?;
        p.push(V::Str(s.part(0, t.len())?));
        Ok(())
    }),
    ("bind", |p| {
        let o = p.pop()?;
        if let V::Arr(a) = &o.v {
            p.bind(a, 0);
        }
        p.stack.push(o);
        Ok(())
    }),
    ("readonly", |_| Ok(())),
    ("executeonly", |_| Ok(())),
    ("noaccess", |_| Ok(())),
    ("rcheck", |p| p.pop().map(|_| p.push(V::Bool(true)))),
    ("wcheck", |p| p.pop().map(|_| p.push(V::Bool(true)))),
    ("gcheck", |p| p.pop().map(|_| p.push(V::Bool(false)))),
    // Files
    ("currentfile", |p| {
        let f = p.files.last().cloned().unwrap_or_default();
        p.push(V::File(f));
        Ok(())
    }),
    ("file", |p| {
        let (_, name) = (p.str()?, p.str()?);
        // Files of this computer stay closed to the program; only itself is there.
        if name.vec() != b"%stdin" {
            return Err(E::Err("undefinedfilename"));
        }
        let f = p.files.first().cloned().unwrap_or_default();
        p.push(V::File(f));
        Ok(())
    }),
    ("filter", Ps::filter),
    ("eexec", Ps::eexec),
    ("closefile", |p| {
        p.file()?.close();
        Ok(())
    }),
    ("read", |p| {
        let f = p.file()?;
        p.fill(&f)?;
        let c = f.take(1).first().copied();
        if let Some(c) = c {
            p.push(V::Int(c as i64));
        }
        p.push(V::Bool(c.is_some()));
        Ok(())
    }),
    ("readstring", |p| p.read_into(false)),
    ("readhexstring", |p| p.read_into(true)),
    ("readline", Ps::readline),
    ("flushfile", |p| {
        let f = p.file()?;
        p.fill(&f)?;
        f.pos.set(f.data.borrow().len());
        Ok(())
    }),
    ("bytesavailable", |p| {
        let f = p.file()?;
        p.fill(&f)?;
        let n = f.data.borrow().len().saturating_sub(f.pos.get());
        p.push(V::Int(n as i64));
        Ok(())
    }),
    ("fileposition", |p| {
        let f = p.file()?;
        p.push(V::Int(f.pos.get() as i64));
        Ok(())
    }),
    ("setfileposition", |p| {
        let (n, f) = (p.count()?, p.file()?);
        p.fill(&f)?;
        let end = f.data.borrow().len();
        f.pos.set(n.min(end));
        Ok(())
    }),
    ("resetfile", |p| p.file().map(drop)),
    ("status", |p| {
        let b = matches!(p.pop()?.v, V::File(f) if !f.shut.get());
        p.push(V::Bool(b));
        Ok(())
    }),
    ("flush", |_| Ok(())),
    ("write", |p| p.pop().and_then(|_| p.pop()).map(drop)),
    ("writestring", |p| p.pop().and_then(|_| p.pop()).map(drop)),
    ("print", |p| p.str().map(drop)),
    ("=", |p| p.pop().map(drop)),
    ("==", |p| p.pop().map(drop)),
    ("stack", |_| Ok(())),
    ("pstack", |_| Ok(())),
    // Resources
    ("findresource", Ps::find_resource),
    ("defineresource", |p| {
        let (kind, v, n) = (p.sym()?, p.pop()?, p.pop()?);
        if &*p.names[kind as usize] == "Font" {
            p.stack.extend([n, v]);
            return p.define_font();
        }
        let k = p.as_key(&n)?;
        p.resources.entry(kind).or_default().put(k, v.clone());
        p.stack.push(v);
        Ok(())
    }),
    ("undefineresource", |p| p.pop().and_then(|_| p.pop()).map(drop)),
    ("resourcestatus", |p| {
        let (kind, n) = (p.sym()?, p.pop()?);
        let k = p.as_key(&n)?;
        let known = p.resources.get(&kind).is_some_and(|d| d.get(k).is_some())
            || match (&*p.names[kind as usize], &n.v) {
                ("FontType", V::Int(i)) => [0, 1, 2, 3, 42].contains(i),
                ("ImageType", V::Int(i)) => [1, 3, 4].contains(i),
                ("PatternType" | "FormType", V::Int(i)) => [1, 2].contains(i),
                ("ShadingType", V::Int(i)) => (1..=7).contains(i),
                ("Filter", V::Name(f)) => ["ASCIIHexDecode", "ASCII85Decode", "LZWDecode", "FlateDecode", "RunLengthDecode", "DCTDecode", "SubFileDecode", "ReusableStreamDecode"].contains(&&*p.names[*f as usize]),
                ("ColorSpaceFamily", V::Name(f)) => ["DeviceGray", "DeviceRGB", "DeviceCMYK", "CIEBasedA", "CIEBasedABC", "CIEBasedDEF", "CIEBasedDEFG", "Indexed", "Separation", "DeviceN", "Pattern"].contains(&&*p.names[*f as usize]),
                _ => false,
            };
        if known {
            p.push(V::Int(0));
            p.push(V::Int(0));
        }
        p.push(V::Bool(known));
        Ok(())
    }),
    ("resourceforall", |p| (0..4).try_for_each(|_| p.pop().map(drop))),
    // The machine
    ("save", |p| {
        if p.saves.len() >= 1000 {
            return Err(E::Err("limitcheck"));
        }
        p.saves.push((p.gs.len(), p.g.clone(), UNDO.with_borrow(Vec::len)));
        p.push(V::Save(p.saves.len() - 1));
        SAVED.set(!p.global);
        Ok(())
    }),
    // ponytail: the drawing state and the dictionaries go back; values changed in arrays since the save stay.
    ("restore", |p| {
        let V::Save(n) = p.pop()?.v else { return Err(TYPE) };
        let (depth, g, changes) = p.saves.get(n).cloned().ok_or(E::Err("invalidrestore"))?;
        p.saves.truncate(n);
        for (d, k, old) in UNDO.with_borrow_mut(|u| u.split_off(changes)).into_iter().rev() {
            match old {
                Some(v) => d.borrow_mut().insert(k, v),
                None => d.borrow_mut().remove(&k),
            };
        }
        SAVED.set(!p.global && !p.saves.is_empty());
        p.gs.truncate(depth);
        p.g = g;
        Ok(())
    }),
    ("setglobal", |p| {
        p.global = p.bool()?;
        SAVED.set(!p.global && !p.saves.is_empty());
        Ok(())
    }),
    ("currentglobal", |p| {
        p.push(V::Bool(p.global));
        Ok(())
    }),
    ("internaldict", |p| {
        p.int()?;
        let d = p.category("\0internal");
        p.push(V::Dict(d));
        Ok(())
    }),
    ("vmstatus", |p| {
        [1, 1_000_000, 1_000_000_000].into_iter().for_each(|v| p.push(V::Int(v)));
        Ok(())
    }),
    ("vmreclaim", |p| p.pop().map(drop)),
    ("setvmthreshold", |p| p.pop().map(drop)),
    // Counted, not timed: a file always reads the same.
    ("usertime", |p| {
        p.push(V::Int(p.steps as i64 / 1000));
        Ok(())
    }),
    ("realtime", |p| {
        p.push(V::Int(p.steps as i64 / 1000));
        Ok(())
    }),
    ("setuserparams", |p| p.dict().map(drop)),
    ("setsystemparams", |p| p.dict().map(drop)),
    ("setdevparams", |p| p.pop().and_then(|_| p.pop()).map(drop)),
    ("currentdevparams", |p| {
        p.pop()?;
        p.push(V::Dict(Default::default()));
        Ok(())
    }),
    ("currentuserparams", |p| {
        p.plenty(&["MaxFontItem", "MinFontCompress", "MaxUPathItem", "MaxFormItem", "MaxPatternItem", "MaxScreenItem", "MaxOpStack", "MaxDictStack", "MaxExecStack", "MaxLocalVM", "VMReclaim", "VMThreshold"]);
        Ok(())
    }),
    ("currentsystemparams", |p| {
        p.plenty(&["MaxFontCache", "MaxOutlineCache", "MaxUPathCache", "MaxFormCache", "MaxPatternCache", "MaxScreenStorage", "MaxDisplayList", "MaxSourceList", "MaxImageBuffer"]);
        Ok(())
    }),
    ("currentobjectformat", |p| {
        p.push(V::Int(0));
        Ok(())
    }),
    ("setobjectformat", |p| p.pop().map(drop)),
    ("setucacheparams", |p| p.marked().map(drop)),
    ("deletefile", |p| p.str().map(drop)),
    // Said to PDF makers only.
    ("pdfmark", |p| p.marked().map(drop)),
    ("setdistillerparams", |p| p.dict().map(drop)),
    ("currentdistillerparams", |p| {
        // Illustrator asks how new it is; for an old one it leaves out what only makers of PDF files want.
        let (d, k) = (Dict::default(), p.name("CoreDistVersion"));
        d.put(Key::Name(k), V::Int(4000).into());
        p.push(V::Dict(Rc::new(d)));
        Ok(())
    }),
];

/// The PostScript of a file: some have a preview for other programs around it.
fn program(b: &[u8]) -> &[u8] {
    if b.starts_with(&[0xC5, 0xD0, 0xD3, 0xC6]) && b.len() > 12 {
        let at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize;
        return b.get(at(4)..at(4).saturating_add(at(8))).unwrap_or(&b[at(4).min(b.len())..]);
    }
    b
}

/// The file as a PDF, and what was left out.
pub(crate) fn to_pdf(bytes: &[u8]) -> Result<(Vec<u8>, String), String> {
    let b = program(bytes);
    // A printer's job may stand before it.
    let start = b.windows(2).take(4096).position(|w| w == b"%!").ok_or("not a PostScript file")?;
    let b = b[start..].to_vec();
    // Programs nest deeper than a thread's usual stack.
    std::thread::Builder::new().stack_size(256 << 20).spawn(move || run(b)).map_err(|e| e.to_string())?.join().unwrap_or_else(|_| Err("the file is damaged, or of a kind Curvexa cannot read".into()))
}

fn run(b: Vec<u8>) -> Result<(Vec<u8>, String), String> {
    let mut p = Ps::new(draw::Out::new(&b));
    p.reset();
    let r = p.run_file(File::new(b));
    let stopped = match r {
        Err(E::Err(what)) => format!("{what} in {}", p.wrong),
        Err(E::Stop) => "it gives up by itself".into(),
        Err(E::Over) => "it never ends, or needs too much memory".into(),
        _ => String::new(),
    };
    p.finish(stopped)
}

/// Reads an EPS or PostScript file into a document.
pub fn import(bytes: &[u8]) -> Result<(Document, Report), String> {
    import_as(bytes, &Default::default())
}

pub fn import_as(bytes: &[u8], wanted: &crate::pdf_import::Wanted) -> Result<(Document, Report), String> {
    let (pdf, note) = to_pdf(bytes)?;
    let (doc, mut report) = crate::pdf_import::import_as(&pdf, wanted)?;
    if !note.is_empty() {
        report.note(&note);
    }
    Ok((doc, report))
}

#[cfg(test)]
mod tests {
    use curvexa_core::{Color, Fill, Geometry};
    use curvexa_trace::bitmap::Bitmap;

    /// One of each kind of thing, 100 × 200 pt with its corner at 10, 20.
    const EPS: &str = r#"%!PS-Adobe-3.0 EPSF-3.0
%%BoundingBox: 10 20 110 220
/a 1 def save /a 2 def restore
a 1 eq { 1 0 0 } { 0 1 0 } ifelse setrgbcolor
10 20 50 100 rectfill
[/Separation (Gold) /DeviceCMYK { dup 0.1 mul exch dup 0.3 mul exch 0.9 mul 0 }] setcolorspace
0.5 setcolor 60 20 50 100 rectfill
/F << /FontType 3 /FontMatrix [.001 0 0 .001 0 0] /FontBBox [0 0 1000 1000]
  /Encoding 256 array 0 1 255 { 1 index exch /.notdef put } for dup 97 /box put
  /BuildChar { pop pop 1000 0 0 0 750 750 setcachedevice 0 0 750 750 rectfill } >> definefont pop
/F findfont 20 scalefont setfont 0 setgray 20 150 moveto (aa) show
gsave 60 130 translate 40 40 scale 2 2 8 [2 0 0 -2 0 2] { <ff0000 00ff00 0000ff ffffff> } false 3 colorimage grestore
gsave 10 180 translate << /ShadingType 4 /ColorSpace [/DeviceRGB] /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8
  /Decode [0 255 0 255 0 1 0 1 0 1] /DataSource <00000000ff00 00640000ff00 00002800ff00> >> shfill grestore
showpage
"#;

    #[test]
    fn reads_an_eps() {
        // Some have a preview for other programs around them.
        let mut wrapped = vec![0xC5, 0xD0, 0xD3, 0xC6, 30, 0, 0, 0];
        wrapped.extend((EPS.len() as u32).to_le_bytes());
        wrapped.resize(30, 0);
        wrapped.extend(EPS.as_bytes());
        wrapped.extend(b"II*\0 a picture");
        for file in [EPS.as_bytes(), &wrapped] {
            let (doc, _) = super::import(file).unwrap();
            assert_eq!((doc.pages.len(), doc.pages[0].width, doc.pages[0].height), (1, 100.0, 200.0));
            let fill = |x, y| doc.shapes().filter(|s| s.bbox().contains(kurbo::Point::new(x, y))).last().map(|s| s.fill.clone());
            assert_eq!(fill(25.0, 150.0), Some(Fill::Solid(Color::Rgb { r: 1.0, g: 0.0, b: 0.0 })), "the restore undid the second a");
            // The ink by its name, at half its strength.
            assert_eq!(doc.inks.iter().map(|i| &*i.name).collect::<Vec<_>>(), ["Gold"]);
            assert_eq!(fill(75.0, 150.0), Some(Fill::Solid(doc.inks[0].at(0.5))));
            // Two boxes of 15 pt for letters, 20 pt apart, their feet at 150 - 20 from below.
            let word = doc.shapes().map(|s| s.bbox()).find(|b| (b.x0 - 10.0).abs() < 0.1 && (b.y1 - 70.0).abs() < 0.1).unwrap();
            assert!((word.x1 - 45.0).abs() < 0.1 && (word.y0 - 55.0).abs() < 0.1, "{word:?}");
            let pictures: Vec<_> = doc.shapes().filter(|s| matches!(s.geometry, Geometry::Image { .. })).collect();
            assert_eq!(pictures.len(), 2, "{:?}", doc.shapes().map(|s| s.geometry.kind_name()).collect::<Vec<_>>());
            let (b, px) = (pictures[0].bbox(), Bitmap::of(pictures[0]).unwrap());
            assert!((b.x0 - 50.0).abs() < 0.1 && (b.y0 - 50.0).abs() < 0.1 && (b.x1 - 90.0).abs() < 0.1 && (b.y1 - 90.0).abs() < 0.1, "{b:?}");
            assert_eq!((px.px(0, 0), px.px(px.w - 1, 0), px.px(0, px.h - 1)), ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]));
            // The gradient: a green triangle over the left of the page's top.
            let px = Bitmap::of(pictures[1]).unwrap();
            let green = |x: f64, y: f64| px.px((x / 100.0 * px.w as f64) as u32, (y / 40.0 * px.h as f64) as u32) == [0, 255, 0, 255];
            assert!(green(10.0, 30.0) && !green(90.0, 5.0));
        }
        // What Illustrator's own programs count on; each has to work for the box to be drawn.
        let asks = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n\
            currentdistillerparams /CoreDistVersion get 5000 lt currentsystemparams /MaxPatternCache get 0 gt and errordict /handleerror get pop SharedFontDirectory pop\n\
            globaldict begin /kept 7 def end kept 7 eq and { clipsave 0 0 1 1 rectclip cliprestore (10 20 30 40 rectfill) 0 () /SubFileDecode filter cvx exec } if showpage";
        let (doc, _) = super::import(asks.as_bytes()).unwrap();
        let b = doc.shapes().next().unwrap().bbox();
        assert!((b.x0 - 10.0).abs() < 0.1 && (b.width() - 30.0).abs() < 0.1 && (b.height() - 40.0).abs() < 0.1, "{b:?}");
        // A letter drawn by a program that asks the whole font how wide it is; a form.
        let whole = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 200 200\n\
            /P << /FontType 3 /FontMatrix [.001 0 0 .001 0 0] /FontBBox [0 0 1000 1000] /Encoding 256 array 0 1 255 { 1 index exch /.notdef put } for\n\
            /BuildChar { pop pop 1000 0 0 0 1000 1000 setcachedevice 0 0 rootfont /Wide get 500 rectfill } >> definefont pop\n\
            /W << /FontType 0 /FMapType 2 /Wide 800 /FontMatrix matrix /Encoding [0] /FDepVector [/P findfont] >> definefont 100 scalefont setfont 10 50 moveto <0041> show\n\
            << /FormType 1 /BBox [0 0 30 30] /Matrix [1 0 0 1 150 0] /PaintProc { pop 5 5 20 20 rectfill } >> execform showpage";
        let (doc, _) = super::import(whole.as_bytes()).unwrap();
        for (x, wide) in [(10.0, 80.0), (155.0, 20.0)] {
            assert!(doc.shapes().map(|s| s.bbox()).any(|b| (b.x0 - x).abs() < 0.1 && (b.width() - wide).abs() < 0.1), "{x}: {:?}", doc.shapes().map(|s| s.bbox()).collect::<Vec<_>>());
        }
        assert_eq!(super::import(b"%!PS\n1 dict /Sought get showpage").unwrap_err(), "the PostScript program does not run: undefined in get (no Sought)");
        assert!(super::import(b"%!PS\n1 0 div showpage").is_err() && super::import(b"no such thing").is_err());
        // Damaged files take more and more: they end.
        for body in ["{ 60000 array } loop", "{ 1 } loop", "{ save } loop"] {
            assert!(super::import(format!("%!PS\n{body}").as_bytes()).is_err(), "{body}");
        }
    }
}
