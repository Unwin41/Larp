//! /bin/sed — akış düzenleyici.
//!
//!   sed [-n] [-E] [-i[SONEK]] [-s] [-e BETİK]... [-f DOSYA] [BETİK] [DOSYA...]
//!
//! Adresler: N, $, /düzenli ifade/, \cİFADEc, ilk~adım, aralık A1,A2 ve `!`.
//! Komutlar: s/ifade/yerine/[g p i N], d, D, p, P, q [kod], Q [kod],
//! a/i/c metin, y/kaynak/hedef/, =, n, N, h, H, g, G, x, { ... }, :etiket,
//! b [etiket], t [etiket], T [etiket], l.
//! Yerine koymada & tüm eşleşme, \1..\9 gruplar, \n satır sonu.
//! Temel sözdizimi öntanımlı (\( \) \{ \} \+ \?); -E genişletilmiş.

#![no_std]
#![no_main]

use larp::regex::Regex;
use larp::{String, ToString, Vec, cli, fs, io};

larp::main!(main);

enum Addr {
    Line(usize),
    Last,
    Re(Option<Regex>),
    Step(usize, usize),
}

enum Repl {
    Lit(String),
    Whole,
    Group(usize),
}

enum Kind {
    Subst { re: Option<Regex>, repl: Vec<Repl>, global: bool, nth: usize, print: bool },
    Delete,
    DeleteFirst,
    Print,
    PrintFirst,
    Quit(i32, bool),
    Append(String),
    Insert(String),
    Change(String),
    Translit(Vec<(char, char)>),
    LineNo,
    Next,
    AppendNext,
    Hold,
    HoldAppend,
    Get,
    GetAppend,
    Exchange,
    Block(usize),
    BlockEnd,
    Label,
    Branch(String, u8),
    List,
}

struct Cmd {
    a1: Option<Addr>,
    a2: Option<Addr>,
    neg: bool,
    kind: Kind,
    active: bool,
    /// Aralık sayısal bitişle başladıysa son satır
    end_line: usize,
}

struct ParseCtx<'a> {
    c: Vec<char>,
    i: usize,
    extended: bool,
    _p: core::marker::PhantomData<&'a ()>,
}

impl ParseCtx<'_> {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }
    fn skip_ws(&mut self) {
        while self.peek().is_some_and(|c| c == ' ' || c == '\t') {
            self.i += 1;
        }
    }
    fn number(&mut self) -> Option<usize> {
        let s = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.c[s..self.i].iter().collect::<String>().parse().ok()
    }
    /// Ayraca kadar oku (ayraç kaçışlı olabilir); \n → satır sonu
    fn until(&mut self, delim: char, keep_escapes: bool) -> Result<String, String> {
        let mut s = String::new();
        loop {
            let c = self.peek().ok_or_else(|| larp::format!("kapanmamış `{delim}`"))?;
            self.i += 1;
            if c == delim {
                return Ok(s);
            }
            if c == '\\' {
                let n = self.peek().ok_or("sonda \\")?;
                self.i += 1;
                if n == delim {
                    s.push(n);
                } else if n == 'n' && !keep_escapes {
                    s.push('\n');
                } else {
                    s.push('\\');
                    s.push(n);
                }
            } else {
                s.push(c);
            }
        }
    }
    fn regex(&self, pat: &str, icase: bool) -> Result<Option<Regex>, String> {
        if pat.is_empty() {
            return Ok(None); // son kullanılan ifade
        }
        let r = if self.extended { Regex::new(pat, icase) } else { Regex::new_basic(pat, icase) };
        r.map(Some).map_err(|e| larp::format!("/{pat}/: {e}"))
    }
    fn addr(&mut self) -> Result<Option<Addr>, String> {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => {
                let n = self.number().unwrap();
                if self.peek() == Some('~') {
                    self.i += 1;
                    let step = self.number().ok_or("geçersiz adım")?;
                    return Ok(Some(Addr::Step(n, step)));
                }
                Ok(Some(Addr::Line(n)))
            }
            Some('$') => {
                self.i += 1;
                Ok(Some(Addr::Last))
            }
            Some('/') | Some('\\') => {
                let delim = if self.peek() == Some('\\') {
                    self.i += 1;
                    self.peek().ok_or("ayraç eksik")?
                } else {
                    '/'
                };
                self.i += 1;
                let pat = self.until(delim, true)?;
                let icase = self.peek() == Some('I');
                if icase {
                    self.i += 1;
                }
                Ok(Some(Addr::Re(self.regex(&pat, icase)?)))
            }
            _ => Ok(None),
        }
    }
    /// a/i/c metni: "a metin" ya da "a\" + yeni satır
    fn text_arg(&mut self) -> String {
        self.skip_ws();
        if self.peek() == Some('\\') {
            self.i += 1;
            if self.peek() == Some('\n') {
                self.i += 1;
            }
        }
        let mut s = String::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == '\\' {
                if let Some(n) = self.peek() {
                    self.i += 1;
                    s.push(n);
                    continue;
                }
            }
            if c == '\n' {
                break;
            }
            s.push(c);
        }
        s
    }
    fn label(&mut self) -> String {
        self.skip_ws();
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if c == ';' || c == '\n' || c == '}' {
                break;
            }
            s.push(c);
            self.i += 1;
        }
        String::from(s.trim())
    }
}

fn parse_repl(s: &str) -> Vec<Repl> {
    let mut out = Vec::new();
    let mut lit = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '&' => {
                out.push(Repl::Lit(core::mem::take(&mut lit)));
                out.push(Repl::Whole);
            }
            '\\' => match it.next() {
                Some(d @ '0'..='9') => {
                    out.push(Repl::Lit(core::mem::take(&mut lit)));
                    out.push(Repl::Group(d as usize - '0' as usize));
                }
                Some('n') => lit.push('\n'),
                Some('t') => lit.push('\t'),
                Some(o) => lit.push(o),
                None => lit.push('\\'),
            },
            c => lit.push(c),
        }
    }
    out.push(Repl::Lit(lit));
    out
}

fn parse(script: &str, extended: bool) -> Result<Vec<Cmd>, String> {
    let mut p = ParseCtx { c: script.chars().collect(), i: 0, extended, _p: core::marker::PhantomData };
    let mut cmds: Vec<Cmd> = Vec::new();
    let mut blocks: Vec<usize> = Vec::new();
    loop {
        while p.peek().is_some_and(|c| c.is_whitespace() || c == ';') {
            p.i += 1;
        }
        if p.peek() == Some('#') {
            while p.peek().is_some_and(|c| c != '\n') {
                p.i += 1;
            }
            continue;
        }
        let Some(_) = p.peek() else { break };
        let a1 = p.addr()?;
        let mut a2 = None;
        if a1.is_some() && p.peek() == Some(',') {
            p.i += 1;
            a2 = Some(p.addr()?.ok_or("aralığın ikinci adresi eksik")?);
        }
        p.skip_ws();
        let mut neg = false;
        while p.peek() == Some('!') {
            neg = true;
            p.i += 1;
            p.skip_ws();
        }
        let c = p.peek().ok_or("komut eksik")?;
        p.i += 1;
        let kind = match c {
            's' => {
                let delim = p.peek().ok_or("s: ayraç eksik")?;
                p.i += 1;
                let pat = p.until(delim, true)?;
                let repl = p.until(delim, true)?;
                let (mut global, mut nth, mut print, mut icase) = (false, 1, false, false);
                loop {
                    match p.peek() {
                        Some('g') => global = true,
                        Some('p') => print = true,
                        Some('i') | Some('I') => icase = true,
                        Some(d) if d.is_ascii_digit() => {
                            nth = p.number().unwrap().max(1);
                            continue;
                        }
                        _ => break,
                    }
                    p.i += 1;
                }
                Kind::Subst { re: p.regex(&pat, icase)?, repl: parse_repl(&repl), global, nth, print }
            }
            'y' => {
                let delim = p.peek().ok_or("y: ayraç eksik")?;
                p.i += 1;
                let src: Vec<char> = p.until(delim, false)?.chars().collect();
                let dst: Vec<char> = p.until(delim, false)?.chars().collect();
                if src.len() != dst.len() {
                    return Err(String::from("y: kaynak ve hedef aynı uzunlukta olmalı"));
                }
                Kind::Translit(src.into_iter().zip(dst).collect())
            }
            'd' => Kind::Delete,
            'D' => Kind::DeleteFirst,
            'p' => Kind::Print,
            'P' => Kind::PrintFirst,
            'q' | 'Q' => {
                p.skip_ws();
                Kind::Quit(p.number().unwrap_or(0) as i32, c == 'q')
            }
            'a' => Kind::Append(p.text_arg()),
            'i' => Kind::Insert(p.text_arg()),
            'c' => Kind::Change(p.text_arg()),
            '=' => Kind::LineNo,
            'l' => Kind::List,
            'n' => Kind::Next,
            'N' => Kind::AppendNext,
            'h' => Kind::Hold,
            'H' => Kind::HoldAppend,
            'g' => Kind::Get,
            'G' => Kind::GetAppend,
            'x' => Kind::Exchange,
            '{' => {
                blocks.push(cmds.len());
                Kind::Block(0)
            }
            '}' => {
                let open = blocks.pop().ok_or("eşleşmeyen }")?;
                let end = cmds.len();
                cmds[open].kind = Kind::Block(end);
                Kind::BlockEnd
            }
            ':' => {
                let l = p.label();
                if l.is_empty() {
                    return Err(String::from(": etiket adı eksik"));
                }
                cmds.push(Cmd { a1: None, a2: None, neg: false, kind: Kind::Label, active: false, end_line: 0 });
                cmds.last_mut().unwrap().kind = Kind::Branch(l, 255);
                continue;
            }
            'b' | 't' | 'T' => Kind::Branch(p.label(), c as u8),
            other => return Err(larp::format!("bilinmeyen komut: `{other}`")),
        };
        cmds.push(Cmd { a1, a2, neg, kind, active: false, end_line: 0 });
    }
    if !blocks.is_empty() {
        return Err(String::from("kapanmamış {"));
    }
    Ok(cmds)
}

struct State {
    quiet: bool,
    last_re: Option<Regex>,
    hold: String,
    out: Vec<u8>,
    sub_flag: bool,
}

fn emit(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(b'\n');
}

fn matches(addr: &Addr, line: &str, n: usize, last: bool, st: &mut State) -> bool {
    match addr {
        Addr::Line(k) => *k == n,
        Addr::Last => last,
        Addr::Step(first, step) => {
            if *step == 0 {
                n == *first
            } else {
                n >= *first && (n - first) % step == 0
            }
        }
        Addr::Re(re) => {
            if let Some(r) = re {
                st.last_re = Some(r.clone());
            }
            st.last_re.as_ref().is_some_and(|r| r.is_match(line))
        }
    }
}

fn substitute(re: &Regex, repl: &[Repl], line: &str, global: bool, nth: usize) -> Option<String> {
    let mut out = String::new();
    let mut pos = 0;
    let mut count = 0;
    let mut changed = false;
    while pos <= line.len() {
        let Some(caps) = re.captures_at(line, pos) else { break };
        let (s, e) = caps[0].unwrap();
        count += 1;
        if count >= nth {
            out.push_str(&line[pos..s]);
            for r in repl {
                match r {
                    Repl::Lit(t) => out.push_str(t),
                    Repl::Whole => out.push_str(&line[s..e]),
                    Repl::Group(g) => {
                        if let Some(Some((a, b))) = caps.get(*g) {
                            out.push_str(&line[*a..*b]);
                        }
                    }
                }
            }
            changed = true;
        } else {
            out.push_str(&line[pos..e]);
        }
        if e == s {
            // Boş eşleşme: bir karakter ilerle
            if let Some(ch) = line[e..].chars().next() {
                out.push(ch);
                pos = e + ch.len_utf8();
            } else {
                pos = e + 1;
            }
        } else {
            pos = e;
        }
        if changed && !global {
            break;
        }
    }
    if !changed {
        return None;
    }
    if pos <= line.len() {
        out.push_str(&line[pos.min(line.len())..]);
    }
    Some(out)
}

/// Bir satır kümesini işler; q ile çıkış kodu
fn run(cmds: &mut [Cmd], input: &[String], st: &mut State) -> Option<i32> {
    let mut idx = 0;
    let mut line_no = 0;
    // D sonrası: yeni satır okumadan kalan desen alanıyla döngü
    let mut carry: Option<String> = None;
    while carry.is_some() || idx < input.len() {
        let mut ps = match carry.take() {
            Some(c) => c,
            None => {
                idx += 1;
                line_no += 1;
                input[idx - 1].clone()
            }
        };
        let mut append_queue: Vec<String> = Vec::new();
        st.sub_flag = false;
        let mut pc = 0;
        let mut restart_without_read = false;
        let mut quit: Option<(i32, bool)> = None;
        let mut deleted = false;
        'cycle: while pc < cmds.len() {
            let last = idx == input.len();
            // Adres
            let selected = {
                let cmd = &mut cmds[pc];
                let a1 = cmd.a1.take();
                let a2 = cmd.a2.take();
                let sel = match (&a1, &a2) {
                    (None, _) => true,
                    (Some(a), None) => matches(a, &ps, line_no, last, st),
                    (Some(a), Some(b)) => {
                        if cmd.active {
                            let end = match b {
                                Addr::Line(k) => line_no >= *k,
                                _ => matches(b, &ps, line_no, last, st),
                            };
                            if end {
                                cmd.active = false;
                            }
                            true
                        } else if matches(a, &ps, line_no, last, st) {
                            cmd.active = !matches!(b, Addr::Line(k) if *k <= line_no);
                            cmd.end_line = line_no;
                            true
                        } else {
                            false
                        }
                    }
                };
                cmd.a1 = a1;
                cmd.a2 = a2;
                sel != cmd.neg
            };
            if !selected {
                if let Kind::Block(end) = cmds[pc].kind {
                    pc = end + 1;
                } else {
                    pc += 1;
                }
                continue;
            }
            match &cmds[pc].kind {
                Kind::Subst { re, repl, global, nth, print } => {
                    if let Some(r) = re {
                        st.last_re = Some(r.clone());
                    }
                    if let Some(r) = st.last_re.clone()
                        && let Some(new) = substitute(&r, repl, &ps, *global, *nth)
                    {
                        ps = new;
                        st.sub_flag = true;
                        if *print {
                            emit(&mut st.out, &ps);
                        }
                    }
                }
                Kind::Delete => {
                    deleted = true;
                    break 'cycle;
                }
                Kind::DeleteFirst => match ps.find('\n') {
                    Some(nl) => {
                        ps = String::from(&ps[nl + 1..]);
                        restart_without_read = true;
                        break 'cycle;
                    }
                    None => {
                        deleted = true;
                        break 'cycle;
                    }
                },
                Kind::Print => emit(&mut st.out, &ps),
                Kind::PrintFirst => emit(&mut st.out, ps.split('\n').next().unwrap_or("")),
                Kind::Quit(code, print) => {
                    quit = Some((*code, *print));
                    break 'cycle;
                }
                Kind::Append(t) => append_queue.push(t.clone()),
                Kind::Insert(t) => emit(&mut st.out, t),
                Kind::Change(t) => {
                    let cmd = &cmds[pc];
                    if cmd.a2.is_none() || !cmd.active {
                        emit(&mut st.out, t);
                    }
                    deleted = true;
                    break 'cycle;
                }
                Kind::Translit(map) => {
                    ps = ps.chars().map(|c| map.iter().find(|(a, _)| *a == c).map_or(c, |(_, b)| *b)).collect();
                }
                Kind::LineNo => emit(&mut st.out, &line_no.to_string()),
                Kind::List => {
                    let mut s = String::new();
                    for ch in ps.chars() {
                        match ch {
                            '\\' => s.push_str("\\\\"),
                            '\t' => s.push_str("\\t"),
                            '\n' => s.push_str("\\n"),
                            c if c.is_control() => s.push_str(&larp::format!("\\{:03o}", c as u32)),
                            c => s.push(c),
                        }
                    }
                    s.push('$');
                    emit(&mut st.out, &s);
                }
                Kind::Next => {
                    if !st.quiet {
                        emit(&mut st.out, &ps);
                    }
                    if idx >= input.len() {
                        deleted = true;
                        break 'cycle;
                    }
                    ps = input[idx].clone();
                    idx += 1;
                    line_no += 1;
                }
                Kind::AppendNext => {
                    if idx >= input.len() {
                        break 'cycle; // GNU: son satırda N yazdırıp biter
                    }
                    ps.push('\n');
                    ps.push_str(&input[idx]);
                    idx += 1;
                    line_no += 1;
                }
                Kind::Hold => st.hold = ps.clone(),
                Kind::HoldAppend => {
                    st.hold.push('\n');
                    st.hold.push_str(&ps);
                }
                Kind::Get => ps = st.hold.clone(),
                Kind::GetAppend => {
                    ps.push('\n');
                    ps.push_str(&st.hold);
                }
                Kind::Exchange => core::mem::swap(&mut ps, &mut st.hold),
                Kind::Block(_) | Kind::BlockEnd | Kind::Label => {}
                Kind::Branch(label, kind) => {
                    let take = match kind {
                        255 => false, // etiket tanımı
                        b'b' => true,
                        b't' => core::mem::replace(&mut st.sub_flag, false),
                        _ => !core::mem::replace(&mut st.sub_flag, false),
                    };
                    if take {
                        if label.is_empty() {
                            break 'cycle;
                        }
                        let target = cmds.iter().position(|c| matches!(&c.kind, Kind::Branch(l, 255) if l == label));
                        match target {
                            Some(t) => {
                                pc = t + 1;
                                continue;
                            }
                            None => {
                                cli::fail(larp::format!("etiket bulunamadı: {label}"));
                            }
                        }
                    }
                }
            }
            pc += 1;
        }
        if !deleted && !restart_without_read && !st.quiet && quit.is_none_or(|(_, print)| print) {
            emit(&mut st.out, &ps);
        }
        for a in append_queue {
            emit(&mut st.out, &a);
        }
        if let Some((code, _)) = quit {
            return Some(code);
        }
        if restart_without_read {
            carry = Some(ps);
        }
    }
    None
}

fn main() -> i32 {
    let a = cli::parse("ef");
    let args = larp::env::args();
    // -i[SONEK] ve -e'leri sırayla topla (cli tek değer tutar)
    let mut scripts: Vec<String> = Vec::new();
    let mut in_place: Option<String> = None;
    let mut i = 1;
    let mut files: Vec<&str> = Vec::new();
    let mut extended = false;
    let mut quiet = false;
    let mut separate = false;
    while i < args.len() {
        let s = args[i];
        i += 1;
        if s == "-e" && i < args.len() {
            scripts.push(String::from(args[i]));
            i += 1;
        } else if s == "-f" && i < args.len() {
            match fs::read_to_string(args[i]) {
                Ok(t) => scripts.push(t),
                Err(e) => cli::fail(larp::format!("{}: {e}", args[i])),
            }
            i += 1;
        } else if let Some(suf) = s.strip_prefix("-i") {
            in_place = Some(String::from(suf));
        } else if s == "-n" || s == "--quiet" {
            quiet = true;
        } else if s == "-E" || s == "-r" {
            extended = true;
        } else if s == "-s" {
            separate = true;
        } else if s == "-h" || s == "--help" {
            cli::usage("sed [-n] [-E] [-i[SONEK]] [-s] [-e BETİK]... [-f DOSYA] [BETİK] [DOSYA...]");
            return 0;
        } else if s.starts_with('-') && s.len() > 1 && s.chars().skip(1).all(|c| "nEsr".contains(c)) {
            quiet |= s.contains('n');
            extended |= s.contains('E') || s.contains('r');
            separate |= s.contains('s');
        } else if scripts.is_empty() && !s.starts_with('-') {
            scripts.push(String::from(s));
        } else {
            files.push(s);
        }
    }
    let _ = a;
    if scripts.is_empty() {
        cli::usage("sed [-n] [-E] [-i[SONEK]] [-s] [-e BETİK]... [-f DOSYA] [BETİK] [DOSYA...]");
        return 2;
    }
    let script = scripts.join("\n");
    let mut cmds = match parse(&script, extended) {
        Ok(c) => c,
        Err(e) => cli::fail(larp::format!("betik: {e}")),
    };
    let read_lines = |data: &[u8]| -> Vec<String> {
        let t = String::from_utf8_lossy(data);
        let t = t.strip_suffix('\n').unwrap_or(&t);
        if t.is_empty() && data.is_empty() { Vec::new() } else { t.split('\n').map(String::from).collect() }
    };
    let mut st = State { quiet, last_re: None, hold: String::new(), out: Vec::new(), sub_flag: false };
    if let Some(suffix) = in_place {
        if files.is_empty() {
            cli::fail("-i için dosya gerekli");
        }
        for f in files {
            let data = fs::read(f).unwrap_or_else(|e| cli::fail(larp::format!("{f}: {e}")));
            st.out.clear();
            for c in cmds.iter_mut() {
                c.active = false;
            }
            let q = run(&mut cmds, &read_lines(&data), &mut st);
            if !suffix.is_empty() {
                let _ = fs::write(&larp::format!("{f}{suffix}"), &data);
            }
            if let Err(e) = fs::write(f, &st.out) {
                cli::fail(larp::format!("{f}: {e}"));
            }
            if let Some(code) = q {
                return code;
            }
        }
        return 0;
    }
    let mut groups: Vec<Vec<String>> = Vec::new();
    if files.is_empty() {
        groups.push(read_lines(&cli::read_input(None).unwrap_or_default()));
    } else if separate {
        for f in &files {
            groups.push(read_lines(&cli::read_input(Some(f)).unwrap_or_else(|e| cli::fail(larp::format!("{f}: {e}")))));
        }
    } else {
        let mut all = Vec::new();
        for f in &files {
            all.extend(read_lines(&cli::read_input(Some(f)).unwrap_or_else(|e| cli::fail(larp::format!("{f}: {e}")))));
        }
        groups.push(all);
    }
    let mut code = 0;
    for g in groups {
        if let Some(c) = run(&mut cmds, &g, &mut st) {
            code = c;
            break;
        }
    }
    let _ = io::write_all(io::STDOUT, &st.out);
    code
}
