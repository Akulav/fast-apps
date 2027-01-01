//! Colours for programs and other files with a grammar. Not a compiler: it knows comments, texts, numbers and the words
//! of a language, one line at a time, which is enough to read by and quick enough to do anew in every frame.

use std::collections::HashSet;
use std::sync::LazyLock;

use fast_common::canvas::mix;
use fast_common::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Plain,
    Comment,
    Text,
    Number,
    Word,
    Type,
    Call,
    Mark,
    Error,
}

impl Kind {
    pub fn colour(self, t: &Theme) -> u32 {
        let (dark, light) = match self {
            Kind::Plain => return t.text,
            Kind::Comment => return mix(t.dim, t.text, 0.05),
            Kind::Text => (0x9fdf9a, 0x125a22),
            Kind::Number => (0xf5b780, 0x833a06),
            Kind::Word => (0xc8adff, 0x5f2bb8),
            Kind::Type => (0x86d6ee, 0x0a5373),
            Kind::Call => (0x9cc2ff, 0x1c47a8),
            Kind::Mark => (0xff9db5, 0x981a44),
            Kind::Error => (0xff8d8d, 0xa01a1a),
        };
        if t.dark { dark } else { light }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Grammar {
    Plain,
    Code,
    Markup,
    Markdown,
    /// Names and values, one in each line.
    Values,
    Log,
    Diff,
}

pub struct Lang {
    pub name: &'static str,
    /// The ends of file names, and whole names.
    files: &'static str,
    grammar: Grammar,
    /// What begins a comment up to the end of the line.
    pub line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    /// What can be around a text in one line.
    quotes: &'static str,
    /// What is around a text that may go over several lines.
    long: &'static [&'static str],
    words: &'static str,
    types: &'static str,
    /// Large and small letters are the same.
    loose: bool,
}

const CODE: Lang = Lang {
    name: "",
    files: "",
    grammar: Grammar::Code,
    line: &["//"],
    block: Some(("/*", "*/")),
    quotes: "\"'",
    long: &[],
    words: "",
    types: "",
    loose: false,
};

pub static LANGS: &[Lang] = &[
    Lang { name: "Plain text", files: "txt text", grammar: Grammar::Plain, line: &[], block: None, quotes: "", ..CODE },
    Lang {
        name: "Batch",
        files: "bat cmd",
        line: &["::", "rem ", "REM ", "Rem ", "@rem ", "@REM "],
        block: None,
        quotes: "\"",
        words: "call cd chdir cls copy defined del dir do echo else endlocal equ errorlevel exist exit for geq goto gtr if in leq lss md mkdir move neq not off on pause popd pushd rd ren rmdir set setlocal shift start title type ver xcopy",
        loose: true,
        ..CODE
    },
    Lang {
        name: "C and C++",
        files: "c h cpp hpp cc cxx hh hxx ino",
        words: "alignas alignof asm auto break case catch class const consteval constexpr constinit const_cast continue co_await co_return co_yield decltype default delete do dynamic_cast else enum explicit export extern false final for friend goto if inline mutable namespace new noexcept nullptr operator override private protected public register reinterpret_cast requires return sizeof static static_assert static_cast struct switch template this thread_local throw true try typedef typeid typename union using virtual volatile while NULL",
        types: "bool char char8_t char16_t char32_t double float int int8_t int16_t int32_t int64_t long short signed size_t ssize_t string uint8_t uint16_t uint32_t uint64_t uintptr_t unsigned vector void wchar_t",
        ..CODE
    },
    Lang {
        name: "C#",
        files: "cs csx",
        words: "abstract as async await base break case catch checked class const continue default delegate do else enum event explicit extern false finally fixed for foreach get goto if implicit in init interface internal is lock nameof namespace new null operator out override params partial private protected public readonly record ref required return sealed set sizeof stackalloc static struct switch this throw true try typeof unchecked unsafe using virtual volatile when where while with yield",
        types: "bool byte char decimal double dynamic float int long nint nuint object sbyte short string uint ulong ushort var void",
        ..CODE
    },
    Lang {
        name: "CSS",
        files: "css scss less",
        line: &[],
        words: "important media import keyframes supports font-face root hover focus active before after not",
        ..CODE
    },
    Lang {
        name: "Changes (diff)",
        files: "diff patch",
        grammar: Grammar::Diff,
        line: &[],
        block: None,
        quotes: "",
        ..CODE
    },
    Lang {
        name: "Go",
        files: "go",
        long: &["`"],
        words: "break case chan const continue default defer else fallthrough false for func go goto if import interface iota map nil package range return select struct switch true type var",
        types: "any bool byte complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr",
        ..CODE
    },
    Lang {
        name: "HTML",
        files: "html htm xhtml vue svelte",
        grammar: Grammar::Markup,
        line: &[],
        block: Some(("<!--", "-->")),
        ..CODE
    },
    Lang {
        name: "INI",
        files: "ini cfg conf inf reg properties editorconfig gitconfig url env desktop",
        grammar: Grammar::Values,
        line: &[";", "#"],
        block: None,
        quotes: "\"",
        words: "true false yes no on off",
        loose: true,
        ..CODE
    },
    Lang {
        name: "Java and Kotlin",
        files: "java kt kts gradle groovy scala",
        long: &["\"\"\""],
        words: "abstract as assert break by case catch class companion const continue data default do else enum extends false final finally for fun if implements import in infix init instanceof interface internal is lateinit lazy native new null object open operator override package permits private protected public record return sealed static strictfp super suspend switch synchronized this throw throws transient true try typealias val var vararg volatile when while yield",
        types: "Any Boolean Byte Char Double Float Int Integer List Long Map Object Set Short String Unit boolean byte char double float int long short void",
        ..CODE
    },
    Lang {
        name: "JavaScript",
        files: "js jsx ts tsx mjs cjs mts cts",
        long: &["`"],
        words: "abstract as async await break case catch class const continue debugger declare default delete do else enum export extends false finally for from function get if implements import in infer instanceof interface keyof let namespace new null of private protected public readonly return satisfies set static super switch this throw true try type typeof undefined var void while with yield",
        types: "Array Date Error Map Math Object Promise Record RegExp Set String any bigint boolean console document never number object string symbol unknown window",
        ..CODE
    },
    Lang {
        name: "JSON",
        files: "json jsonc json5 webmanifest ipynb code-workspace",
        quotes: "\"",
        words: "true false null",
        ..CODE
    },
    Lang { name: "Log", files: "log", grammar: Grammar::Log, line: &[], block: None, quotes: "", ..CODE },
    Lang {
        name: "Lua",
        files: "lua",
        line: &["--"],
        block: Some(("--[[", "]]")),
        long: &[],
        words: "and break do else elseif end false for function goto if in local nil not or repeat return then true until while",
        types: "coroutine io math os package string table",
        ..CODE
    },
    Lang {
        name: "Markdown",
        files: "md markdown mkd",
        grammar: Grammar::Markdown,
        line: &[],
        block: Some(("```", "```")),
        quotes: "",
        ..CODE
    },
    Lang {
        name: "PHP",
        files: "php phtml",
        line: &["//", "#"],
        words: "abstract and array as break callable case catch class clone const continue declare default do echo else elseif empty enum extends false final finally fn for foreach function global goto if implements include include_once instanceof insteadof interface isset list match namespace new null or print private protected public readonly require require_once return static switch this throw trait true try unset use var while xor yield",
        types: "bool float int iterable mixed never object self string void",
        loose: true,
        ..CODE
    },
    Lang {
        name: "PowerShell",
        files: "ps1 psm1 psd1",
        line: &["#"],
        block: Some(("<#", "#>")),
        words: "begin break catch class continue data define do dynamicparam else elseif end enum exit filter finally for foreach from function hidden if in param process return static switch throw trap try until using var while -and -or -not -eq -ne -gt -ge -lt -le -like -notlike -match -notmatch -contains -in -is -as -join -split -replace $true $false $null",
        types: "array bool byte char datetime decimal double float hashtable int long object pscustomobject regex string switch void",
        loose: true,
        ..CODE
    },
    Lang {
        name: "Python",
        files: "py pyw pyi",
        line: &["#"],
        block: None,
        long: &["\"\"\"", "'''"],
        words: "False None True and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return self try while with yield",
        types: "bool bytearray bytes complex dict float frozenset int list object set str tuple type",
        ..CODE
    },
    Lang {
        name: "Ruby",
        files: "rb rake gemspec Gemfile Rakefile",
        line: &["#"],
        block: Some(("=begin", "=end")),
        words: "BEGIN END alias and begin break case class def defined? do else elsif end ensure false for if in module next nil not or private protected public raise redo require rescue retry return self super then true undef unless until when while yield",
        ..CODE
    },
    Lang {
        name: "Rust",
        files: "rs",
        quotes: "\"",
        long: &["r#\"\"#"],
        words: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self static struct super trait true type union unsafe use where while",
        types: "Arc Box Cow Err None Ok Option Path PathBuf Rc Result Self Some String Vec bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize",
        ..CODE
    },
    Lang {
        name: "Shell",
        files: "sh bash zsh fish profile bashrc zshrc Dockerfile Makefile makefile mk gitignore",
        line: &["#"],
        block: None,
        words: "alias break case cd continue declare do done echo elif else esac eval exec exit export fi for function if in local read readonly return set shift source test then trap unset until while ADD ARG CMD COPY ENTRYPOINT ENV EXPOSE FROM LABEL RUN USER VOLUME WORKDIR",
        ..CODE
    },
    Lang {
        name: "SQL",
        files: "sql",
        line: &["--"],
        words: "add all alter and any as asc between by case check column commit constraint create cross database declare default delete desc distinct drop else end exists foreign from full group having if in index inner insert into is join key left like limit not null offset on or order outer primary procedure references return right rollback select set table then top transaction trigger truncate union unique update use values view when where with",
        types: "bigint binary bit blob boolean char date datetime decimal double float int integer json money nvarchar real smallint text time timestamp tinyint uuid varbinary varchar",
        loose: true,
        ..CODE
    },
    Lang {
        name: "TOML",
        files: "toml lock",
        grammar: Grammar::Values,
        line: &["#"],
        block: None,
        long: &["\"\"\"", "'''"],
        words: "true false",
        ..CODE
    },
    Lang {
        name: "XML",
        files: "xml svg xaml xsd xsl xslt csproj vcxproj props targets config manifest plist rss resx iml",
        grammar: Grammar::Markup,
        line: &[],
        block: Some(("<!--", "-->")),
        ..CODE
    },
    Lang {
        name: "YAML",
        files: "yml yaml",
        grammar: Grammar::Values,
        line: &["#"],
        block: None,
        words: "true false null yes no on off",
        ..CODE
    },
];

pub fn plain() -> &'static Lang {
    &LANGS[0]
}

pub fn by_name(name: &str) -> &'static Lang {
    LANGS.iter().find(|l| l.name == name).unwrap_or(plain())
}

/// What a file is by its name.
pub fn of_name(file: &str) -> &'static Lang {
    let end = file.rsplit('.').next().unwrap_or(file);
    let is = |l: &&Lang| l.files.split(' ').any(|f| f.eq_ignore_ascii_case(end) || f == file);
    LANGS.iter().find(is).unwrap_or(plain())
}

/// Every end of a file name that is known here, for "Open with". Not of what is run or followed by a double click.
#[cfg(test)]
pub fn extensions() -> impl Iterator<Item = &'static str> {
    LANGS
        .iter()
        .flat_map(|l| l.files.split(' '))
        .filter(|f| !["bat", "cmd", "reg", "url"].contains(f))
        .filter(|f| f.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
}

/// What goes on from one line to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Normal,
    Block,
    /// Within one of `long`.
    Long(u8),
    /// Within a tag, and in a text there.
    Tag,
    Quote(u8),
}

type Make = Box<dyn FnOnce() -> Words + Send>;
type Words = (HashSet<&'static str>, HashSet<&'static str>);

static WORDS: LazyLock<Vec<LazyLock<Words, Make>>> = LazyLock::new(|| {
    let words =
        |l: &'static Lang| -> Make { Box::new(move || (l.words.split(' ').collect(), l.types.split(' ').collect())) };
    LANGS.iter().map(|l| LazyLock::new(words(l))).collect()
});

/// What has a colour in a line: from, to and what it is.
pub type Spans = Vec<(usize, usize, Kind)>;

impl Lang {
    pub fn is_plain(&self) -> bool {
        self.grammar == Grammar::Plain
    }

    fn known(&self, word: &str) -> Kind {
        let at = LANGS.iter().position(|l| std::ptr::eq(l, self)).unwrap_or(0);
        let (words, types) = &*WORDS[at];
        let small;
        let word = if self.loose {
            small = word.to_ascii_lowercase();
            &small
        } else {
            word
        };
        if word.is_empty() {
            Kind::Plain
        } else if words.contains(word) {
            Kind::Word
        } else if types.contains(word) {
            Kind::Type
        } else {
            Kind::Plain
        }
    }

    /// The colours of a line, and how the next one begins. Without `spans` only the latter.
    pub fn colour(&self, line: &str, state: State, spans: &mut Spans) -> State {
        match self.grammar {
            Grammar::Plain => State::Normal,
            Grammar::Code => self.code(line, 0, state, spans),
            Grammar::Markup => self.markup(line, state, spans),
            Grammar::Values => self.values(line, state, spans),
            Grammar::Markdown => self.markdown(line, state, spans),
            Grammar::Log => {
                self.log(line, spans);
                State::Normal
            }
            Grammar::Diff => {
                let kind = match line.as_bytes().first() {
                    _ if line.starts_with("+++") || line.starts_with("---") => Kind::Word,
                    Some(b'+') => Kind::Text,
                    Some(b'-') => Kind::Error,
                    Some(b'@') => Kind::Type,
                    _ => Kind::Plain,
                };
                push(spans, 0, line.len(), kind);
                State::Normal
            }
        }
    }

    /// Goes on with what an earlier line began. Where it ends, or None if it goes on.
    fn rest(&self, line: &str, from: usize, state: State) -> Option<usize> {
        let end = match state {
            State::Block => self.block?.1,
            State::Long(at) => match *self.long.get(at as usize)? {
                "r#\"\"#" => "\"#",
                mark => mark,
            },
            State::Quote(b'"') => "\"",
            State::Quote(_) => "'",
            _ => return Some(from),
        };
        let mut at = from;
        loop {
            let found = at + line.get(at..)?.find(end)?;
            // in code, a backslash takes the next letter's meaning away
            let marks = line.as_bytes()[..found].iter().rev().take_while(|b| **b == b'\\').count();
            if marks % 2 == 1 && matches!(state, State::Long(_)) && end != "\"#" {
                at = found + 1;
                continue;
            }
            return Some(found + end.len());
        }
    }

    fn code(&self, line: &str, from: usize, state: State, spans: &mut Spans) -> State {
        let bytes = line.as_bytes();
        let mut at = from;
        if state != State::Normal {
            let kind = if state == State::Block { Kind::Comment } else { Kind::Text };
            match self.rest(line, from, state) {
                Some(end) => {
                    push(spans, from, end, kind);
                    at = end;
                }
                None => {
                    push(spans, from, line.len(), kind);
                    return state;
                }
            }
        }
        while at < bytes.len() {
            let (byte, rest) = (bytes[at], &line[at..]);
            if byte == b' ' || byte == b'\t' {
                at += 1;
                continue;
            }
            if let Some((begin, _)) = self.block
                && rest.starts_with(begin)
            {
                match self.rest(line, at + begin.len(), State::Block) {
                    Some(end) => {
                        push(spans, at, end, Kind::Comment);
                        at = end;
                        continue;
                    }
                    None => {
                        push(spans, at, line.len(), Kind::Comment);
                        return State::Block;
                    }
                }
            }
            // "http://" in a shell script, $# and a#b are no comments
            let alone = at == 0 || matches!(bytes[at - 1], b' ' | b'\t' | b';' | b'(' | b'{' | b'}');
            if self.line.iter().any(|m| rest.starts_with(m) && (*m == "//" || *m == "--" || alone)) {
                push(spans, at, line.len(), Kind::Comment);
                return State::Normal;
            }
            if let Some((i, mark)) =
                self.long.iter().enumerate().find(|(_, m)| rest.starts_with(if **m == "r#\"\"#" { "r#\"" } else { m }))
            {
                let begin = if *mark == "r#\"\"#" { 3 } else { mark.len() };
                let inside = State::Long(i as u8);
                match self.rest(line, at + begin, inside) {
                    Some(end) => {
                        push(spans, at, end, Kind::Text);
                        at = end;
                        continue;
                    }
                    None => {
                        push(spans, at, line.len(), Kind::Text);
                        return inside;
                    }
                }
            }
            if self.quotes.as_bytes().contains(&byte) {
                let end = quoted(bytes, at);
                // the name of a value in JSON
                let name = self.name == "JSON" && line[end..].trim_start().starts_with(':');
                push(spans, at, end, if name { Kind::Type } else { Kind::Text });
                at = end;
                continue;
            }
            // 'x' in Rust is a letter, 'a a lifetime
            if byte == b'\'' && self.name == "Rust" {
                let letter = rest[1..].chars().next().map_or(0, |c| c.len_utf8());
                let end = if rest[1..].starts_with('\\') {
                    quoted(bytes, at)
                } else if bytes.get(at + 1 + letter) == Some(&b'\'') {
                    at + letter + 2
                } else {
                    at + 1
                };
                push(spans, at, end, Kind::Text);
                at = end;
                continue;
            }
            if byte.is_ascii_digit() {
                let end = number(bytes, at);
                push(spans, at, end, Kind::Number);
                at = end;
                continue;
            }
            if byte == b'#' && matches!(self.name, "C and C++" | "C#") || byte == b'@' && self.name != "Batch" {
                let end = word_end(line, at + 1);
                push(spans, at, end, Kind::Mark);
                at = end.max(at + 1);
                continue;
            }
            let sign = matches!(byte, b'$' | b'-') && self.name == "PowerShell"
                || byte == b'$' && matches!(self.name, "Shell" | "PHP");
            let mut end = word_end(line, at + sign as usize);
            if self.name == "CSS" && end > at {
                end = at
                    + bytes[at..]
                        .iter()
                        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-' || **b == b'_')
                        .count();
            }
            if end == at + sign as usize {
                at += rest.chars().next().map_or(1, char::len_utf8);
                continue;
            }
            let kind = match self.known(&line[at..end]) {
                Kind::Plain if sign && byte == b'$' => Kind::Type,
                Kind::Plain if bytes.get(end) == Some(&b'(') => Kind::Call,
                Kind::Plain
                    if self.name == "Rust" && bytes.get(end) == Some(&b'!') && bytes.get(end + 1) != Some(&b'=') =>
                {
                    Kind::Call
                }
                Kind::Plain if self.name == "CSS" && line[end..].trim_start().starts_with(':') => Kind::Type,
                kind => kind,
            };
            push(spans, at, end, kind);
            at = end;
        }
        State::Normal
    }

    fn values(&self, line: &str, state: State, spans: &mut Spans) -> State {
        if state != State::Normal {
            return self.code(line, 0, state, spans);
        }
        let words = line.trim_start();
        let start = line.len() - words.len();
        if words.starts_with('[') && !matches!(self.name, "YAML") {
            let end = words.rfind(']').map_or(line.len(), |at| start + at + 1);
            push(spans, start, end, Kind::Mark);
            return self.code(line, end, State::Normal, spans);
        }
        let comment = self.line.iter().any(|m| words.starts_with(m));
        let from = match words.find(if self.name == "YAML" { ':' } else { '=' }).filter(|_| !comment) {
            Some(at) => {
                let name = words[..at].trim_start_matches(['-', ' ']);
                let begin = start + at - name.len();
                push(spans, begin, begin + name.trim_end().len(), Kind::Type);
                start + at + 1
            }
            None => start,
        };
        self.code(line, from, State::Normal, spans)
    }

    fn markup(&self, line: &str, state: State, spans: &mut Spans) -> State {
        let (mut at, mut state) = (0, state);
        let bytes = line.as_bytes();
        while at < line.len() {
            match state {
                State::Block | State::Quote(_) => {
                    let kind = if state == State::Block { Kind::Comment } else { Kind::Text };
                    let Some(end) = self.rest(line, at, state) else {
                        push(spans, at, line.len(), kind);
                        return state;
                    };
                    push(spans, at, end, kind);
                    at = end;
                    state = if state == State::Block { State::Normal } else { State::Tag };
                }
                State::Tag => match bytes[at] {
                    b'>' => {
                        push(spans, at, at + 1, Kind::Word);
                        at += 1;
                        state = State::Normal;
                    }
                    quote @ (b'"' | b'\'') => {
                        push(spans, at, at + 1, Kind::Text);
                        at += 1;
                        state = State::Quote(quote);
                    }
                    b'/' | b'?' => {
                        push(spans, at, at + 1, Kind::Word);
                        at += 1;
                    }
                    _ => {
                        let long =
                            line[at..].find(['=', '>', '"', '\'', ' ', '\t', '/', '?']).unwrap_or(line.len() - at);
                        push(spans, at, at + long, Kind::Type);
                        at += long.max(1);
                    }
                },
                _ => {
                    let Some(next) = line[at..].find('<').map(|n| at + n) else {
                        break;
                    };
                    if line[next..].starts_with("<!--") {
                        push(spans, next, next + 4, Kind::Comment);
                        (at, state) = (next + 4, State::Block);
                        continue;
                    }
                    let name = line[next + 1..].trim_start_matches(['/', '?', '!']);
                    let begin = line.len() - name.len();
                    let end = begin + name.find([' ', '\t', '>', '/', '?']).unwrap_or(name.len());
                    if end == begin {
                        at = next + 1;
                        continue;
                    }
                    push(spans, next, end, Kind::Word);
                    (at, state) = (end, State::Tag);
                }
            }
        }
        state
    }

    fn markdown(&self, line: &str, state: State, spans: &mut Spans) -> State {
        let words = line.trim_start();
        let start = line.len() - words.len();
        let fence = words.starts_with("```");
        if fence || state == State::Block {
            push(spans, 0, line.len(), Kind::Text);
            return if fence == (state == State::Block) { State::Normal } else { State::Block };
        }
        if words.starts_with('#') {
            push(spans, start, line.len(), Kind::Word);
            return State::Normal;
        }
        if words.starts_with('>') {
            push(spans, start, line.len(), Kind::Comment);
            return State::Normal;
        }
        let list = words.len() - words.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if words.starts_with("- ") || words.starts_with("* ") || words.starts_with("+ ") {
            push(spans, start, start + 1, Kind::Mark);
        } else if list > 0 && words[list..].starts_with(". ") {
            push(spans, start, start + list + 1, Kind::Mark);
        }
        let mut at = start;
        while let Some(next) = line[at..].find(['`', '*', '[']).map(|n| at + n) {
            let rest = &line[next..];
            let inside =
                |mark: &str| rest[mark.len()..].find(mark).filter(|l| *l > 0).map(|l| next + l + 2 * mark.len());
            let (end, kind) = if rest.starts_with('`') {
                (inside("`"), Kind::Text)
            } else if rest.starts_with("**") {
                (inside("**"), Kind::Number)
            } else if rest.starts_with('[') {
                let close = rest.find("](").and_then(|m| rest[m..].find(')').map(|e| next + m + e + 1));
                (close, Kind::Call)
            } else {
                (None, Kind::Plain)
            };
            if let Some(end) = end {
                push(spans, next, end, kind);
            }
            at = end.unwrap_or(next + 1);
        }
        State::Normal
    }

    fn log(&self, line: &str, spans: &mut Spans) {
        let (bytes, mut at) = (line.as_bytes(), 0);
        while at < bytes.len() {
            if bytes[at].is_ascii_digit() {
                let end = at + bytes[at..].iter().take_while(|b| b.is_ascii_digit() || b":.,-/".contains(b)).count();
                push(spans, at, end, Kind::Number);
                at = end;
                continue;
            }
            let end = word_end(line, at);
            if end == at {
                at += line[at..].chars().next().map_or(1, char::len_utf8);
                continue;
            }
            let kind = match &*line[at..end].to_ascii_lowercase() {
                "error" | "err" | "fatal" | "critical" | "failed" | "failure" | "exception" | "panic" => Kind::Error,
                "warning" | "warn" => Kind::Mark,
                "info" | "information" | "notice" => Kind::Type,
                "debug" | "trace" | "verbose" => Kind::Comment,
                "ok" | "success" | "succeeded" | "done" => Kind::Text,
                _ => Kind::Plain,
            };
            push(spans, at, end, kind);
            at = end;
        }
    }
}

fn push(spans: &mut Spans, from: usize, to: usize, kind: Kind) {
    if to > from && kind != Kind::Plain {
        spans.push((from, to, kind));
    }
}

/// The end of a text in quotation marks, which is the end of the line if it has none.
fn quoted(bytes: &[u8], at: usize) -> usize {
    let (quote, mut end) = (bytes[at], at + 1);
    while end < bytes.len() {
        match bytes[end] {
            b'\\' => end += 1,
            b if b == quote => return end + 1,
            _ => {}
        }
        end += 1;
    }
    bytes.len()
}

fn number(bytes: &[u8], at: usize) -> usize {
    let mut end = at;
    while let Some(b) = bytes.get(end) {
        let more = b.is_ascii_alphanumeric() || *b == b'_';
        // 1.5 but not 1..5 or 1.max()
        let point = *b == b'.' && bytes.get(end + 1).is_some_and(u8::is_ascii_digit);
        if !(more || point) {
            break;
        }
        end += 1;
    }
    end
}

fn word_end(line: &str, at: usize) -> usize {
    let rest = line.get(at..).unwrap_or_default();
    at + rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len())
}

/// The bracket that belongs to the one at this place, in a part of a text.
pub fn partner(text: &[u8], at: usize) -> Option<usize> {
    const PAIRS: [(u8, u8); 3] = [(b'(', b')'), (b'[', b']'), (b'{', b'}')];
    let here = *text.get(at)?;
    let (pair, forward) = PAIRS.iter().find_map(|p| match here {
        b if b == p.0 => Some((p, true)),
        b if b == p.1 => Some((p, false)),
        _ => None,
    })?;
    let mut deep = 0i32;
    let mut look = |i: usize| {
        deep += (text[i] == pair.0) as i32 - (text[i] == pair.1) as i32;
        deep == 0
    };
    if forward { (at..text.len()).find(|i| look(*i)) } else { (0..=at).rev().find(|i| look(*i)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fast_common::theme::{DARK, LIGHT};

    /// Every part that has a colour.
    fn parts<'a>(lang: &str, lines: &[&'a str]) -> Vec<(&'a str, Kind)> {
        let (lang, mut state, mut all) = (of_name(lang), State::Normal, Vec::new());
        for line in lines {
            let mut spans = Vec::new();
            state = lang.colour(line, state, &mut spans);
            all.extend(spans.iter().map(|(a, b, k)| (&line[*a..*b], *k)));
        }
        all
    }

    #[test]
    fn setup_knows_all_extensions() {
        let setup = include_str!("../../../installer/fast-apps.iss");
        let all: Vec<_> = extensions().collect();
        assert!(setup.contains(&format!("#define TextExtensions \"{}\"", all.join(","))), "{}", all.join(","));
    }

    #[test]
    fn code() {
        let rust =
            parts("a.rs", &["fn main() { let x: u8 = 0x1f; // one", "/* two", "*/ \"a\\\"b\" 'c' &'a str println!()"]);
        assert_eq!(
            rust,
            [
                ("fn", Kind::Word),
                ("main", Kind::Call),
                ("let", Kind::Word),
                ("u8", Kind::Type),
                ("0x1f", Kind::Number),
                ("// one", Kind::Comment),
                ("/* two", Kind::Comment),
                ("*/", Kind::Comment),
                ("\"a\\\"b\"", Kind::Text),
                ("'c'", Kind::Text),
                ("'", Kind::Text),
                ("str", Kind::Type),
                ("println", Kind::Call),
            ]
        );
        let python = parts("a.py", &["x = '''one # no", "two''' # yes", "def f(): pass"]);
        assert_eq!(python[..3], [("'''one # no", Kind::Text), ("two'''", Kind::Text), ("# yes", Kind::Comment)]);
        assert_eq!(parts("a.json", &["{\"a\": [1.5, \"b\", null]}"])[0], ("\"a\"", Kind::Type));
        assert_eq!(parts("a.sh", &["curl http://x $HOME # c"]).last(), Some(&("# c", Kind::Comment)));
        assert_eq!(parts("A.BAT", &["ECHO hi", "rem no"]), [("ECHO", Kind::Word), ("rem no", Kind::Comment)]);
    }

    #[test]
    fn others() {
        let html = parts("a.html", &["<a href=\"x", "y\">t</a><!-- c", "-->z"]);
        assert_eq!(
            html,
            [
                ("<a", Kind::Word),
                ("href", Kind::Type),
                ("\"", Kind::Text),
                ("x", Kind::Text),
                ("y\"", Kind::Text),
                (">", Kind::Word),
                ("</a", Kind::Word),
                (">", Kind::Word),
                ("<!--", Kind::Comment),
                (" c", Kind::Comment),
                ("-->", Kind::Comment),
            ]
        );
        assert_eq!(parts("a.ini", &["[x]", "a b = 5 ; c"])[..2], [("[x]", Kind::Mark), ("a b", Kind::Type)]);
        assert_eq!(parts("a.yml", &["- key: true"]), [("key", Kind::Type), ("true", Kind::Word)]);
        assert_eq!(parts("a.md", &["# T", "a `b` **c** [d](e)"]).len(), 4);
        assert_eq!(parts("a.log", &["12:30 ERROR x"]), [("12:30", Kind::Number), ("ERROR", Kind::Error)]);
        assert!(parts("a.txt", &["if 1"]).is_empty());
    }

    /// Nothing may break it, whatever a file has in it: every end is between two characters, and in order.
    #[test]
    fn any_line() {
        let bits = [
            "\"",
            "'",
            "\\",
            "ä",
            "\u{1F600}",
            "/*",
            "*/",
            "#",
            "<",
            ">",
            "<!--",
            "`",
            "**",
            "[",
            "](",
            "=",
            ":",
            "1",
            ".",
            "a",
            " ",
            "$",
            "-",
            "r#\"",
            "@",
            "'''",
            "```",
        ];
        let mut seed = 5u32;
        for lang in LANGS {
            let mut state = State::Normal;
            for _ in 0..1500 {
                let line: String = (0..8)
                    .map(|_| {
                        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                        bits[(seed >> 16) as usize % bits.len()]
                    })
                    .collect();
                let mut spans = Vec::new();
                state = lang.colour(&line, state, &mut spans);
                let mut last = 0;
                for (from, to, _) in spans {
                    assert!(from >= last && line.get(from..to).is_some(), "{} {line:?} {from} {to}", lang.name);
                    last = to;
                }
            }
        }
    }

    #[test]
    fn brackets() {
        let text = b"f(a[1], (b))";
        assert_eq!([1, 3, 11, 8].map(|at| partner(text, at)), [Some(11), Some(5), Some(1), Some(10)]);
        assert_eq!((partner(text, 0), partner(b"((", 0)), (None, None));
    }

    #[test]
    fn readable() {
        let light = |c: u32| {
            let part = |at: u32| ((c >> at & 255) as f32 / 255.0).powf(2.2);
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0) + 0.05
        };
        let kinds =
            [Kind::Comment, Kind::Text, Kind::Number, Kind::Word, Kind::Type, Kind::Call, Kind::Mark, Kind::Error];
        for t in [DARK, LIGHT] {
            for kind in kinds {
                // on the background, and on a card over it
                for behind in [t.background, t.surface, mix(t.background, t.accent, 0.2)] {
                    let (a, b) = (light(kind.colour(&t)), light(behind));
                    assert!(a.max(b) / a.min(b) >= 4.5, "{kind:?} dark {} {:.2}", t.dark, a.max(b) / a.min(b));
                }
            }
        }
    }

    #[test]
    fn names() {
        assert_eq!(of_name("Makefile").name, "Shell");
        assert_eq!(of_name("x.unknown").name, "Plain text");
        for lang in LANGS {
            assert!(std::ptr::eq(by_name(lang.name), lang));
        }
        let all: Vec<_> = extensions().collect();
        assert_eq!(all.len(), all.iter().collect::<HashSet<_>>().len());
    }
}
