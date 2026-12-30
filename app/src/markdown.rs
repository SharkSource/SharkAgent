//! Leitura do subconjunto de Markdown que os modelos usam em respostas sobre
//! código. O que não é reconhecido aparece como texto comum.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    /// Endereço, quando o trecho é um link.
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph(Vec<Span>),
    Heading(Vec<Span>),
    /// `marker` é "•" ou o número da lista; `level` é a profundidade.
    Item {
        level: usize,
        marker: String,
        spans: Vec<Span>,
    },
    Quote(Vec<Span>),
    Code {
        /// Como escrita depois das crases; vazia se não houver.
        language: String,
        text: String,
    },
    /// Linhas de células; a primeira é o cabeçalho.
    Table(Vec<Vec<Vec<Span>>>),
    Rule,
}

pub fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut lines = text.lines().peekable();

    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let block = if let Some(fence) = fence_of(trimmed) {
            let indent = line.len() - trimmed.len();
            let info = trimmed.trim_start_matches(['`', '~']);
            let language = info.split_whitespace().next().unwrap_or_default().to_owned();
            let mut code = Vec::new();
            // Sem o fechamento, a resposta ainda está chegando: vai até o fim.
            for line in lines.by_ref() {
                if line.trim().starts_with(fence) && line.trim().chars().all(|c| fence.starts_with(c)) {
                    break;
                }
                code.push(outdent(line, indent));
            }
            Some(Block::Code {
                language,
                text: code.join("\n"),
            })
        } else if trimmed.starts_with('|') {
            let mut table = vec![trimmed];
            while let Some(row) = lines.next_if(|row| row.trim_start().starts_with('|')) {
                table.push(row.trim_start());
            }
            Some(Block::Table(rows(&table)))
        } else if let Some(first) = trimmed.strip_prefix('>') {
            let mut quote = vec![first.trim()];
            while let Some(line) = lines.next_if(|line| line.trim_start().starts_with('>')) {
                quote.push(line.trim_start()[1..].trim());
            }
            Some(Block::Quote(spans(&quote.join("\n"))))
        } else if is_rule(trimmed) {
            Some(Block::Rule)
        } else if let Some(title) = heading(trimmed) {
            Some(Block::Heading(spans(title)))
        } else {
            item(line).map(|(level, marker, text)| Block::Item {
                level,
                marker,
                spans: spans(text),
            })
        };

        if block.is_some() || trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
        } else {
            paragraph.push(line.trim_end());
        }
        blocks.extend(block);
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn flush(paragraph: &mut Vec<&str>, blocks: &mut Vec<Block>) {
    if !paragraph.is_empty() {
        blocks.push(Block::Paragraph(spans(&paragraph.join("\n"))));
        paragraph.clear();
    }
}

fn fence_of(line: &str) -> Option<&'static str> {
    ["```", "~~~"].into_iter().find(|fence| line.starts_with(fence))
}

/// Tira do começo da linha até `most` bytes de espaço. Um espaço pode ter mais de um byte.
fn outdent(line: &str, most: usize) -> &str {
    let spaces = line.len() - line.trim_start().len();
    &line[line.floor_char_boundary(most.min(spaces))..]
}

fn is_rule(line: &str) -> bool {
    let line = line.trim_end();
    line.len() >= 3
        && ['-', '*', '_']
            .iter()
            .any(|mark| line.chars().all(|c| c == *mark))
}

/// Separa as células e descarta a linha de traços abaixo do cabeçalho.
fn rows(table: &[&str]) -> Vec<Vec<Vec<Span>>> {
    let cells = |row: &&str| cells(row).iter().map(|cell| spans(cell.trim())).collect();
    let is_content = |row: &&&str| !row.chars().all(|c| "|-: ".contains(c));
    table.iter().filter(is_content).map(cells).collect()
}

/// Em `\|` e dentro de um trecho de código, a barra é texto, e não o fim da célula.
fn cells(row: &str) -> Vec<String> {
    let row = row.trim();
    let mut rest = row.strip_prefix('|').unwrap_or(row);
    let (mut cells, mut cell) = (Vec::new(), String::new());
    while let Some(c) = rest.chars().next() {
        let (ticks, after) = rest.split_at(rest.len() - rest.trim_start_matches('`').len());
        let size = if rest.starts_with("\\|") {
            2
        } else if ticks.is_empty() {
            c.len_utf8()
        } else {
            // Sem o fechamento, a crase é só um caractere.
            let code = after.find(ticks).map_or(0, |end| end + ticks.len());
            ticks.len() + code
        };
        if c == '|' {
            cells.push(std::mem::take(&mut cell));
        } else {
            cell.push_str(&rest[..size].replace("\\|", "|"));
        }
        rest = &rest[size..];
    }
    if !cell.trim().is_empty() {
        cells.push(cell);
    }
    cells
}

fn heading(line: &str) -> Option<&str> {
    let title = line.trim_start_matches('#');
    let level = line.len() - title.len();
    (1..=6)
        .contains(&level)
        .then(|| title.strip_prefix(' '))
        .flatten()
}

fn item(line: &str) -> Option<(usize, String, &str)> {
    let trimmed = line.trim_start();
    let level = (line.len() - trimmed.len()) / 2;
    if let Some(text) = ["- ", "* ", "+ "]
        .iter()
        .find_map(|bullet| trimmed.strip_prefix(bullet))
    {
        return Some((level, "•".into(), text));
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    let text = trimmed[digits..].strip_prefix(". ")?;
    (1..=3)
        .contains(&digits)
        .then(|| (level, format!("{}.", &trimmed[..digits]), text))
}

/// Lê `[texto](endereço)` no começo de `text`; devolve também o que vem depois.
fn link(text: &str) -> Option<(&str, &str, &str)> {
    let (label, rest) = text.strip_prefix('[')?.split_once("](")?;
    let (target, rest) = rest.split_once(')')?;
    let valid = !label.is_empty() && !label.contains(['[', '\n']) && !target.contains(char::is_whitespace);
    valid.then_some((label, target, rest))
}

/// O servidor para onde um link leva, se o texto dele não disser: "Baixar" ou mesmo
/// "banco.com" podem levar a qualquer lugar.
pub fn destination<'a>(label: &str, address: &'a str) -> Option<&'a str> {
    let after_scheme = |text: &'a str| text.split_once("://").map_or(text, |(_, rest)| rest);
    let place = after_scheme(address).split(['/', '\\', '?', '#']).next()?;
    // O que vem antes do "@" é um nome de usuário, e não o servidor.
    let host = place.rsplit('@').next()?;
    let label = label.trim();
    let label = label.split_once("://").map_or(label, |(_, rest)| rest);
    let label = label.strip_prefix("www.").unwrap_or(label);
    let said = label
        .strip_prefix(host.strip_prefix("www.").unwrap_or(host))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']));
    (!said && !host.is_empty()).then_some(host)
}

/// Separa os trechos entre `**`. Código entre crases também vira negrito, porque
/// a interface não troca de fonte no meio de um parágrafo; o conteúdo é literal.
fn spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut current = String::new();
    let mut bold = false;
    let mut push = |text: String, bold, link| {
        if !text.is_empty() {
            spans.push(Span { text, bold, link });
        }
    };
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let (ticks, after) = rest.split_at(rest.len() - rest.trim_start_matches('`').len());
        if !ticks.is_empty() {
            // Sem o fechamento, a crase é só um caractere.
            if let Some((code, after)) = after.split_once(ticks) {
                push(std::mem::take(&mut current), bold, None);
                push(code.to_owned(), true, None);
                rest = after;
            } else {
                current.push_str(ticks);
                rest = after;
            }
        } else if let Some((label, target, after)) = link(rest) {
            push(std::mem::take(&mut current), bold, None);
            // Um caminho de arquivo não abre no navegador: fica como código.
            let web = target.starts_with("https://") || target.starts_with("http://");
            let label = label.trim_matches('`').to_owned();
            push(label, bold || !web, web.then(|| target.to_owned()));
            rest = after;
        } else if rest.starts_with("**") && (bold || rest[2..].contains("**")) {
            // Só abre negrito se ele também fechar; "2 ** 3" continua como está.
            push(std::mem::take(&mut current), bold, None);
            bold = !bold;
            rest = &rest[2..];
        } else {
            current.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    push(current, bold, None);
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Vec<Span> {
        vec![Span {
            text: text.into(),
            ..Span::default()
        }]
    }

    fn code(language: &str, text: &str) -> Block {
        Block::Code {
            language: language.into(),
            text: text.into(),
        }
    }

    #[test]
    fn reads_tables_quotes_and_rules() {
        let table = vec![vec![plain("a"), plain("b")], vec![plain("1"), Vec::new()]];
        assert_eq!(parse("| a | b |\n|---|:-:|\n| 1 | |"), [Block::Table(table)]);
        assert_eq!(
            parse("> um\n> dois\n---\nfim"),
            [
                Block::Quote(plain("um\ndois")),
                Block::Rule,
                Block::Paragraph(plain("fim"))
            ]
        );
    }

    #[test]
    fn a_bar_inside_a_cell_does_not_end_it() {
        assert_eq!(
            cells(r"| `a | b` | c \| d | `e \| f` | g` |"),
            [" `a | b` ", " c | d ", " `e | f` ", " g` "]
        );
        assert_eq!(cells("| a || b"), [" a ", "", " b"]);
    }

    /// Entradas sorteadas, sempre as mesmas: nenhuma resposta pode derrubar o app.
    #[test]
    fn survives_any_text() {
        const PIECES: [&str; 24] = [
            "`",
            "``",
            "```",
            "~~~",
            "|",
            "\\|",
            "**",
            "*",
            "[",
            "](",
            ")",
            "- ",
            "1. ",
            "> ",
            "# ",
            "\n",
            " ",
            "\u{a0}",
            "\u{3000}",
            "ção",
            "🦈",
            "---",
            "https://x",
            "\r\n",
        ];
        let mut seed = 7u64;
        let mut dice = |sides: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % sides as u64) as usize
        };
        for _ in 0..20_000 {
            let text: String = (0..dice(16)).map(|_| PIECES[dice(PIECES.len())]).collect();
            parse(&text);
        }
        assert_eq!(parse("  ```\n\u{3000}x\n  ```"), [code("", "\u{3000}x")]);
    }

    #[test]
    fn reads_links() {
        let found = spans("veja [a doc](https://x.dev/a) e [`main`](src/main.rs), não [isto] (nem isto)");
        assert_eq!(found[1].link.as_deref(), Some("https://x.dev/a"));
        assert_eq!(
            (found[3].text.as_str(), found[3].bold, &found[3].link),
            ("main", true, &None)
        );
        assert_eq!(found[4].text, ", não [isto] (nem isto)");
    }

    #[test]
    fn a_link_tells_where_it_goes() {
        for (label, address, shown) in [
            ("a doc", "https://x.dev/a?b=c", Some("x.dev")),
            ("x.dev/a", "https://x.dev/a", None),
            ("https://www.x.dev", "https://x.dev/", None),
            ("banco.com", "https://banco.com.y.io/", Some("banco.com.y.io")),
            ("banco.com", "https://banco.com@y.io/", Some("y.io")),
            ("x.dev.y.io", "https://x.dev", Some("x.dev")),
            ("local", "http://localhost:3000", Some("localhost:3000")),
        ] {
            assert_eq!(destination(label, address), shown, "{label} {address}");
        }
    }

    #[test]
    fn splits_blocks() {
        let blocks = parse("# Título\numa\nduas\n\n- item\n  1. sub\n```rust\nfn a() {}\n\n  x\n```\nfim");
        assert_eq!(
            blocks,
            [
                Block::Heading(plain("Título")),
                Block::Paragraph(plain("uma\nduas")),
                Block::Item {
                    level: 0,
                    marker: "•".into(),
                    spans: plain("item")
                },
                Block::Item {
                    level: 1,
                    marker: "1.".into(),
                    spans: plain("sub")
                },
                code("rust", "fn a() {}\n\n  x"),
                Block::Paragraph(plain("fim")),
            ]
        );
    }

    #[test]
    fn unfinished_fence_runs_to_the_end() {
        assert_eq!(parse("```\nação"), [code("", "ação")]);
        assert_eq!(parse("- a\n  ```\n  x\n  ```")[1], code("", "x"));
    }

    #[test]
    fn reads_bold_and_inline_code() {
        let bold = |text: &str| Span {
            text: text.into(),
            bold: true,
            link: None,
        };
        assert_eq!(
            spans("é **isto** aqui"),
            [plain("é ")[0].clone(), bold("isto"), plain(" aqui")[0].clone()]
        );
        assert_eq!(spans("`a ** b ** c`"), [bold("a ** b ** c")]);
        assert_eq!(spans("``a`b``"), [bold("a`b")]);
        assert_eq!(spans("sem `fim"), plain("sem `fim"));
        assert_eq!(spans("2 ** 3"), plain("2 ** 3"));
    }

    #[test]
    fn keeps_ordinary_text() {
        assert_eq!(parse("#tag 2024. ok"), [Block::Paragraph(plain("#tag 2024. ok"))]);
    }
}
