//! As cores do código: palavras da linguagem, textos, números e comentários. Serve para ler, e
//! não para compilar: o que não é reconhecido fica na cor comum.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Word,
    Text,
    Number,
    Comment,
}

struct Language {
    names: &'static [&'static str],
    words: &'static str,
    /// O que começa um comentário até o fim da linha.
    line: &'static [&'static str],
    /// Começo e fim de um comentário de várias linhas.
    block: Option<(&'static str, &'static str)>,
    quotes: &'static str,
}

const C_BLOCK: Option<(&str, &str)> = Some(("/*", "*/"));

const LANGUAGES: [Language; 17] = [
    Language {
        names: &["rust", "rs"],
        words: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while",
        line: &["//"],
        block: C_BLOCK,
        quotes: "\"",
    },
    Language {
        names: &[
            "javascript",
            "js",
            "jsx",
            "mjs",
            "cjs",
            "typescript",
            "ts",
            "tsx",
            "mts",
            "cts",
            "vue",
            "svelte",
        ],
        words: "abstract as async await break case catch class const continue debugger declare default delete do else enum export extends false finally for from function get if implements import in instanceof interface keyof let namespace new null of private protected public readonly return satisfies set static super switch this throw true try type typeof undefined var void while with yield",
        line: &["//"],
        block: C_BLOCK,
        quotes: "\"'`",
    },
    Language {
        names: &["python", "py", "pyi", "pyw"],
        words: "False None True and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return self try while with yield",
        line: &["#"],
        block: None,
        quotes: "\"'",
    },
    Language {
        names: &["csharp", "cs", "c#"],
        words: "abstract as async await base bool break byte case catch char class const continue decimal default delegate do double else enum event extern false finally float for foreach get if implicit in init int interface internal is lock long namespace new null object operator out override params partial private protected public readonly record ref return sealed set short static string struct switch this throw true try typeof uint using var virtual void volatile when where while yield",
        line: &["//"],
        block: C_BLOCK,
        quotes: "\"'",
    },
    Language {
        names: &[
            "java", "kotlin", "kt", "kts", "scala", "swift", "dart", "groovy", "gradle",
        ],
        words: "abstract as async await boolean break case catch class companion const continue data default do double else enum extends extension false final finally float for fun func guard if implements import in init inner instanceof int interface internal is lateinit let long mixin native new nil null object open override package private protected protocol public required return sealed self static struct super suspend switch synchronized this throw throws true try typealias val var void volatile when where while yield",
        line: &["//"],
        block: C_BLOCK,
        quotes: "\"'",
    },
    Language {
        names: &[
            "c",
            "h",
            "cpp",
            "c++",
            "cc",
            "cxx",
            "hpp",
            "hxx",
            "ino",
            "arduino",
            "objectivec",
            "m",
        ],
        words: "alignas auto bool break case catch char class const constexpr continue decltype default define delete do double else endif enum explicit extern false float for friend goto if ifdef ifndef include inline int long mutable namespace new noexcept nullptr operator override pragma private protected public register return short signed sizeof static struct switch template this throw true try typedef typename union unsigned using virtual void volatile while",
        line: &["//"],
        block: C_BLOCK,
        quotes: "\"'",
    },
    Language {
        names: &["go", "golang"],
        words: "any break case chan const continue default defer else error fallthrough false for func go goto if import int interface map nil package range return select string struct switch true type var",
        line: &["//"],
        block: C_BLOCK,
        quotes: "\"'`",
    },
    Language {
        names: &["php"],
        words: "abstract and array as break case catch class clone const continue declare default do echo else elseif extends false final finally fn for foreach function global if implements include instanceof interface isset match namespace new null or print private protected public readonly require require_once return static switch throw trait true try unset use var while yield",
        line: &["//", "#"],
        block: C_BLOCK,
        quotes: "\"'",
    },
    Language {
        names: &["css", "scss", "sass", "less"],
        words: "",
        line: &[],
        block: C_BLOCK,
        quotes: "\"'",
    },
    Language {
        names: &["json", "jsonc", "json5"],
        words: "false null true",
        line: &["//"],
        block: C_BLOCK,
        quotes: "\"",
    },
    Language {
        names: &[
            "bash",
            "sh",
            "shell",
            "zsh",
            "console",
            "dockerfile",
            "makefile",
            "make",
        ],
        words: "alias break case cd continue do done echo elif else esac exit export fi for function if in local read return set shift source then unset until while ADD ARG CMD COPY ENTRYPOINT ENV EXPOSE FROM RUN USER WORKDIR",
        line: &["#"],
        block: None,
        quotes: "\"'",
    },
    Language {
        names: &["powershell", "ps1", "psm1", "pwsh"],
        words: "begin break catch class continue do else elseif end exit filter finally for foreach function if in param process return switch throw trap try until using while",
        line: &["#"],
        block: Some(("<#", "#>")),
        quotes: "\"'",
    },
    Language {
        names: &["ruby", "rb", "elixir", "ex", "exs", "r", "perl", "pl", "nix"],
        words: "alias and begin break case class def defmodule do else elsif end ensure false fn for function if in include let module my next nil not or require rescue return self sub super then true unless until use when while with yield",
        line: &["#"],
        block: None,
        quotes: "\"'",
    },
    Language {
        names: &[
            "yaml",
            "yml",
            "toml",
            "ini",
            "cfg",
            "conf",
            "env",
            "properties",
            "editorconfig",
        ],
        words: "false no null true yes",
        line: &["#", ";"],
        block: None,
        quotes: "\"'",
    },
    Language {
        names: &["sql", "mysql", "postgres", "postgresql", "sqlite", "plsql"],
        words: "add all alter and as asc begin between by case cast check column commit constraint create cross database default delete desc distinct drop else end exists foreign from full function grant group having if in index inner insert into is join key left like limit not null on or order outer primary references returning right rollback select set table then transaction trigger union unique update using values view when where with",
        line: &["--"],
        block: C_BLOCK,
        quotes: "'\"",
    },
    Language {
        names: &["lua", "haskell", "hs"],
        words: "and break case data deriving do else elseif end false for function goto if import in instance let local module nil not of or repeat return then true type until where while",
        line: &["--"],
        block: None,
        quotes: "\"'",
    },
    Language {
        names: &[
            "html", "htm", "xhtml", "xml", "svg", "xaml", "csproj", "props", "plist",
        ],
        words: "",
        line: &[],
        block: Some(("<!--", "-->")),
        quotes: "\"",
    },
];

fn find(language: &str) -> Option<&'static Language> {
    let name = language.to_lowercase();
    LANGUAGES.iter().find(|known| known.names.contains(&&*name))
}

/// Os trechos a colorir, na ordem e sem se cruzarem. `language` é a escrita depois das crases ou a
/// extensão do arquivo.
pub fn tokens(code: &str, language: &str) -> Vec<(Range<usize>, Token)> {
    let Some(language) = find(language) else {
        return Vec::new();
    };
    let is_markup = language.names.contains(&"xml");
    // No SQL e no HTML tanto faz escrever em maiúsculas.
    let any_case = language.names.contains(&"sql");
    let words: Vec<&str> = language.words.split(' ').collect();
    let mut found = Vec::new();
    let mut at = 0;
    let mut before = '\n';
    while let Some(c) = code[at..].chars().next() {
        let rest = &code[at..];
        let line = || rest.find('\n').unwrap_or(rest.len());
        let word = |c: char| c.is_alphanumeric() || c == '_';
        // Em "http://" e em "#fff" não há comentário.
        let apart = before.is_whitespace() || !matches!(c, '#' | ';' | '/') || c == '/' && before != ':';
        let (size, token) =
            if let Some((start, end)) = language.block.filter(|(start, _)| rest.starts_with(start)) {
                let size = rest[start.len()..].find(end);
                let size = size.map_or(rest.len(), |size| start.len() + size + end.len());
                (size, Some(Token::Comment))
            } else if apart && language.line.iter().any(|start| rest.starts_with(start)) {
                (line(), Some(Token::Comment))
            } else if language.quotes.contains(c) && !(c == '\'' && word(before)) {
                (quoted(rest, c, language), Some(Token::Text))
            } else if is_markup && c == '<' {
                let name = rest[1..].trim_start_matches(['/', '?', '!']);
                let size = rest.len()
                    - name
                        .trim_start_matches(|c: char| word(c) || "-:.".contains(c))
                        .len();
                (size, (size > 1).then_some(Token::Word))
            } else if c.is_ascii_digit() && !word(before) {
                let size = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.');
                (size.unwrap_or(rest.len()), Some(Token::Number))
            } else if word(c) {
                let size = rest.find(|c| !word(c)).unwrap_or(rest.len());
                let name = &rest[..size];
                let known = !matches!(before, '.' | '-' | '$' | '@')
                    && words
                        .iter()
                        .any(|known| *known == name || any_case && known.eq_ignore_ascii_case(name));
                (size, known.then_some(Token::Word))
            } else {
                (c.len_utf8(), None)
            };
        if let Some(token) = token {
            found.push((at..at + size, token));
        }
        before = code[at..at + size].chars().next_back().unwrap_or(c);
        at += size;
    }
    found
}

/// Até onde vai o texto que começa em `rest`. Sem o fechamento, acaba na linha.
fn quoted(rest: &str, quote: char, language: &Language) -> usize {
    let triple = [quote; 3].iter().collect::<String>();
    if language.names.contains(&"python") && rest.starts_with(&triple) {
        return rest[3..].find(&triple).map_or(rest.len(), |end| end + 6);
    }
    let many_lines = quote == '`' || language.names.contains(&"rust");
    let mut escaped = false;
    for (at, c) in rest.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '\n' if !many_lines => return at,
            c if c == quote => return at + c.len_utf8(),
            _ => {}
        }
    }
    rest.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(code: &str, language: &str) -> Vec<(String, Token)> {
        let found = tokens(code, language).into_iter();
        found
            .map(|(range, token)| (code[range].to_owned(), token))
            .collect()
    }

    fn expect(code: &str, language: &str, expected: &[(&str, Token)]) {
        let expected: Vec<_> = expected
            .iter()
            .map(|(text, token)| (text.to_string(), *token))
            .collect();
        assert_eq!(read(code, language), expected, "{code}");
    }

    #[test]
    fn paints_words_texts_numbers_and_comments() {
        use Token::{Comment, Number, Text, Word};
        expect(
            "let a = \"x // y\"; // é 1",
            "rust",
            &[("let", Word), ("\"x // y\"", Text), ("// é 1", Comment)],
        );
        expect(
            "fn a<'b>(x: &'b str) { 10 }",
            "rs",
            &[("fn", Word), ("10", Number)],
        );
        expect(
            "const u = `a\n${b}`, k = 'https://x'",
            "ts",
            &[("const", Word), ("`a\n${b}`", Text), ("'https://x'", Text)],
        );
        expect(
            "'''a\nb''' # c",
            "python",
            &[("'''a\nb'''", Text), ("# c", Comment)],
        );
        expect(
            "SELECT 1 -- x\nfrom t",
            "sql",
            &[("SELECT", Word), ("1", Number), ("-- x", Comment), ("from", Word)],
        );
        expect(
            "<!-- a -->\n<b c=\"d\">",
            "html",
            &[("<!-- a -->", Comment), ("<b", Word), ("\"d\"", Text)],
        );
        expect("cor: a#fff # sim", "yaml", &[("# sim", Comment)]);
        expect("a.for(x)", "js", &[]);
        expect("qualquer let 1", "", &[]);
    }

    #[test]
    fn an_unfinished_text_ends_with_the_line() {
        expect(
            "a = \"b\nc = 1",
            "toml",
            &[("\"b", Token::Text), ("1", Token::Number)],
        );
        expect("/* a", "css", &[("/* a", Token::Comment)]);
    }

    /// Entradas sorteadas, sempre as mesmas: os trechos ficam em ordem e em limites de letra.
    #[test]
    fn survives_any_code() {
        const PIECES: [&str; 18] = [
            "\"", "'", "`", "\\", "//", "/*", "*/", "#", "<", "-->", "\n", " ", "ção", "🦈", "fn", "1.5",
            "$", "'''",
        ];
        let mut seed = 11u64;
        let mut dice = |sides: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % sides as u64) as usize
        };
        for turn in 0..20_000 {
            let code: String = (0..dice(14)).map(|_| PIECES[dice(PIECES.len())]).collect();
            let language = LANGUAGES[turn % LANGUAGES.len()].names[0];
            let mut end = 0;
            for (range, _) in tokens(&code, language) {
                assert!(range.start >= end && range.end > range.start, "{code:?}");
                assert!(code.get(range.clone()).is_some());
                end = range.end;
            }
        }
    }
}
