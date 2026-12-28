//! Basit, satır tabanlı sözdizimi renklendirme.

use larp::dil;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Plain,
    Rust,
    Shell,
    C,
    Config,
    Markdown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Normal,
    Keyword,
    Type,
    String,
    Number,
    Comment,
    Macro,
    Heading,
    Variable,
}

impl Style {
    pub fn ansi(self) -> &'static str {
        match self {
            Style::Normal => "\x1b[0m",
            Style::Keyword => "\x1b[0m\x1b[35m",
            Style::Type => "\x1b[0m\x1b[33m",
            Style::String => "\x1b[0m\x1b[32m",
            Style::Number => "\x1b[0m\x1b[36m",
            Style::Comment => "\x1b[0m\x1b[90m",
            Style::Macro => "\x1b[0m\x1b[34m",
            Style::Heading => "\x1b[0m\x1b[1;34m",
            Style::Variable => "\x1b[0m\x1b[36m",
        }
    }
}

impl Lang {
    pub fn from_path(p: &str) -> Lang {
        let lower = p.to_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        let name = lower.rsplit('/').next().unwrap_or("");
        match ext {
            "rs" => Lang::Rust,
            "sh" | "lsh" => Lang::Shell,
            "c" | "h" | "cpp" | "hpp" => Lang::C,
            "conf" | "toml" | "ini" | "cfg" => Lang::Config,
            "md" => Lang::Markdown,
            _ if name.starts_with('.') && name.ends_with("rc") || name == "lshrc" => Lang::Shell,
            _ => Lang::Plain,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Plain => "metin",
            Lang::Rust => "Rust",
            Lang::Shell => "kabuk",
            Lang::C => "C",
            Lang::Config => dil!("yapılandırma", "configuration"),
            Lang::Markdown => "Markdown",
        }
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Lang::Rust => &[
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn",
                "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self",
                "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while",
            ],
            Lang::Shell => &[
                "if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac", "in", "function", "return",
                "export", "alias", "source", "cd", "echo", "exit", "set", "unset",
            ],
            Lang::C => &[
                "auto", "break", "case", "const", "continue", "default", "do", "else", "enum", "extern", "for", "goto", "if",
                "inline", "return", "sizeof", "static", "struct", "switch", "typedef", "union", "volatile", "while", "#include",
                "#define", "#ifdef", "#ifndef", "#endif", "#if", "#else",
            ],
            Lang::Config => &["true", "false", "yes", "no", "on", "off"],
            _ => &[],
        }
    }

    fn types(self) -> &'static [&'static str] {
        match self {
            Lang::Rust => &[
                "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "bool",
                "char", "str", "String", "Vec", "Option", "Result", "Box", "Arc", "Some", "None", "Ok", "Err",
            ],
            Lang::C => &["int", "char", "void", "long", "short", "unsigned", "signed", "float", "double", "size_t", "bool"],
            _ => &[],
        }
    }

    fn line_comment(self) -> Option<&'static str> {
        match self {
            Lang::Rust | Lang::C => Some("//"),
            Lang::Shell | Lang::Config => Some("#"),
            _ => None,
        }
    }
}

/// Satırdaki her karakter için bir stil döner.
pub fn highlight(lang: Lang, line: &[char]) -> Vec<Style> {
    let mut out = alloc::vec![Style::Normal; line.len()];
    if lang == Lang::Plain {
        return out;
    }
    if lang == Lang::Markdown {
        let first = line.iter().find(|c| !c.is_whitespace());
        let st = match first {
            Some('#') => Style::Heading,
            Some('>') => Style::Comment,
            Some('-' | '*') => Style::Keyword,
            _ => Style::Normal,
        };
        out.fill(st);
        // `kod` parçaları
        let mut in_code = false;
        for (i, c) in line.iter().enumerate() {
            if *c == '`' {
                in_code = !in_code;
                out[i] = Style::String;
            } else if in_code {
                out[i] = Style::String;
            }
        }
        return out;
    }
    if lang == Lang::Config {
        let first = line.iter().position(|c| !c.is_whitespace());
        if let Some(f) = first {
            if line[f] == '[' {
                out[f..].fill(Style::Heading);
                return out;
            }
        }
        if let Some(eq) = line.iter().position(|c| *c == '=' || *c == ':') {
            out[..eq].fill(Style::Type);
        }
    }
    let comment: Option<Vec<char>> = lang.line_comment().map(|c| c.chars().collect());
    let kws = lang.keywords();
    let types = lang.types();
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        // Yorum
        if let Some(cm) = &comment {
            if line[i..].starts_with(cm) && (lang != Lang::Shell || i == 0 || line[i - 1].is_whitespace()) {
                out[i..].fill(Style::Comment);
                break;
            }
        }
        // Dizeler
        if c == '"' || (c == '\'' && lang != Lang::Rust) {
            let start = i;
            i += 1;
            while i < line.len() && line[i] != c {
                if line[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            let end = (i + 1).min(line.len());
            out[start..end].fill(Style::String);
            i = end;
            continue;
        }
        // Rust karakter sabitleri ('a', '\n'); yaşam süreleri ('a) dokunulmaz
        if c == '\'' && lang == Lang::Rust {
            if i + 2 < line.len() && line[i + 2] == '\'' {
                out[i..i + 3].fill(Style::String);
                i += 3;
                continue;
            }
            if i + 3 < line.len() && line[i + 1] == '\\' && line[i + 3] == '\'' {
                out[i..i + 4].fill(Style::String);
                i += 4;
                continue;
            }
        }
        // Kabuk değişkenleri
        if c == '$' && lang == Lang::Shell {
            let start = i;
            i += 1;
            if i < line.len() && line[i] == '{' {
                while i < line.len() && line[i] != '}' {
                    i += 1;
                }
                i = (i + 1).min(line.len());
            } else {
                while i < line.len() && (line[i].is_alphanumeric() || line[i] == '_' || line[i] == '?') {
                    i += 1;
                }
            }
            out[start..i].fill(Style::Variable);
            continue;
        }
        // Sayılar
        if c.is_ascii_digit() && (i == 0 || !(line[i - 1].is_alphanumeric() || line[i - 1] == '_')) {
            let start = i;
            while i < line.len() && (line[i].is_ascii_alphanumeric() || line[i] == '_' || line[i] == '.') {
                i += 1;
            }
            out[start..i].fill(Style::Number);
            continue;
        }
        // Sözcükler
        if c.is_alphabetic() || c == '_' || c == '#' {
            let start = i;
            i += 1;
            while i < line.len() && (line[i].is_alphanumeric() || line[i] == '_') {
                i += 1;
            }
            let word: alloc::string::String = line[start..i].iter().collect();
            if lang == Lang::Rust && i < line.len() && line[i] == '!' {
                out[start..=i].fill(Style::Macro);
                i += 1;
                continue;
            }
            if kws.contains(&word.as_str()) {
                out[start..i].fill(Style::Keyword);
            } else if types.contains(&word.as_str()) || (lang == Lang::Rust && word.chars().next().is_some_and(char::is_uppercase)) {
                out[start..i].fill(Style::Type);
            }
            continue;
        }
        i += 1;
    }
    out
}
