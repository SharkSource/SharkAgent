//! Do Markdown de uma resposta aos trechos que a voz fala.

use crate::markdown::{self, Block, Span};

/// Frases maiores que isto são divididas nas vírgulas, para a próxima parte ficar
/// pronta antes de a anterior acabar.
const LONG: usize = 45;
/// Sem pontuação onde dividir, corta em qualquer espaço a partir daqui. Cada parte
/// precisa caber nos nove segundos de `model::MAX_CODES`.
const TOO_LONG: usize = 70;

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub text: String,
    /// Último trecho de um parágrafo ou item: pede uma pausa depois.
    pub ends_block: bool,
    starts_sentence: bool,
}

/// Quantas partes não mudam mais, mesmo que a resposta continue a chegar: todas, menos
/// as da última frase, que pode estar pela metade.
pub fn settled(parts: &[Part]) -> usize {
    parts.iter().rposition(|part| part.starts_sentence).unwrap_or(0)
}

/// Código fica de fora; o resto é lido na ordem.
pub fn parts(answer: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    for block in markdown::parse(answer) {
        match block {
            Block::Paragraph(spans) | Block::Heading(spans) | Block::Quote(spans) => {
                // Cada linha é uma frase própria, como em um endereço ou uma lista sem marcador.
                plain(&spans)
                    .lines()
                    .for_each(|line| block_parts(line, &mut parts));
            }
            Block::Item { marker, spans, .. } => {
                let number = marker.trim_end_matches(['.', ')']);
                let number = if number.parse::<u32>().is_ok() {
                    format!("{number}: ")
                } else {
                    String::new()
                };
                block_parts(&(number + &plain(&spans).replace('\n', " ")), &mut parts);
            }
            Block::Table(rows) => {
                for row in rows {
                    let cells = row.iter().map(|cell| plain(cell)).filter(|cell| !cell.is_empty());
                    block_parts(&cells.collect::<Vec<_>>().join(", "), &mut parts);
                }
            }
            Block::Code { .. } | Block::Rule => {}
        }
    }
    parts
}

fn plain(spans: &[Span]) -> String {
    spans.iter().map(|span| span.text.as_str()).collect()
}

fn block_parts(text: &str, parts: &mut Vec<Part>) {
    let mut text = speakable(text);
    if !text.contains(char::is_alphabetic) {
        return;
    }
    if !text.ends_with(['.', '!', '?', ',', ';', ':']) {
        text.push('.');
    }
    let sentences = cut(&text, 10, |part, rest| {
        part.ends_with(['.', '!', '?']) && rest.starts_with(char::is_uppercase)
    });
    for sentence in sentences {
        let first = parts.len();
        let clauses = if letters(sentence) > LONG {
            cut(sentence, 18, |part, _| part.ends_with([',', ';', ':']))
        } else {
            vec![sentence]
        };
        for clause in clauses {
            let pieces = cut(clause, 18, |part, _| letters(part) >= TOO_LONG);
            parts.extend(pieces.into_iter().map(|piece| Part {
                text: piece.to_owned(),
                ends_block: false,
                starts_sentence: false,
            }));
        }
        parts[first].starts_sentence = true;
    }
    if let Some(last) = parts.last_mut() {
        last.ends_block = true;
    }
}

fn letters(text: &str) -> usize {
    text.chars().count()
}

/// Corta nos espaços aceitos por `ends`, que recebe o que vem antes e depois. Pedaços
/// com menos de `shortest` letras ficam com o vizinho: sozinhos, o modelo os fala mal.
fn cut(text: &str, shortest: usize, ends: impl Fn(&str, &str) -> bool) -> Vec<&str> {
    let (mut parts, mut from) = (Vec::new(), 0);
    for (at, _) in text.match_indices(' ') {
        let (part, rest) = (&text[from..at], &text[at + 1..]);
        if ends(part, rest) && letters(part) >= shortest && letters(rest) >= shortest {
            parts.push(part);
            from = at + 1;
        }
    }
    parts.push(&text[from..]);
    parts
}

/// Troca o que só faz sentido escrito: endereços, caminhos, símbolos e algarismos.
fn speakable(text: &str) -> String {
    let words: String = text.split_whitespace().map(|word| spoken(word) + " ").collect();
    let words = numbers(&pronounceable(&words));
    // A troca de símbolos pode deixar espaços sobrando e pontuação solta.
    let mut result = String::with_capacity(words.len());
    for word in words.split_whitespace() {
        let loose = word
            .chars()
            .all(|c| matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | '-'));
        if !result.is_empty() && !loose {
            result.push(' ');
        }
        if !loose || result.ends_with(char::is_alphanumeric) {
            result.push_str(word);
        }
    }
    result
}

fn spoken(word: &str) -> String {
    let inner = word.trim_matches(|c: char| !c.is_alphanumeric());
    let tail = word.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    let tail = &word[tail.len()..];
    if word.contains("://") {
        return format!("link{tail}");
    }
    // De um caminho, só o nome do arquivo; "e/ou" não é um caminho.
    let is_path = inner.contains('\\')
        || inner.matches('/').count() > 1
        || (inner.contains('/') && inner.contains('.'));
    let name;
    let word = if is_path {
        name = inner.rsplit(['\\', '/']).next().unwrap_or(inner).to_owned() + tail;
        &name
    } else {
        word
    };
    let mut result = String::with_capacity(word.len());
    let mut chars = word.chars().peekable();
    let mut before = ' ';
    while let Some(c) = chars.next() {
        let next = chars.peek().copied().unwrap_or(' ');
        match c {
            // "main.rs", mas não "3.500" nem o fim da frase.
            '.' if before.is_alphanumeric() && next.is_alphabetic() => result.push_str(" ponto "),
            '%' => result.push_str(" por cento"),
            '+' => result.push_str(" mais "),
            '=' => result.push_str(" igual a "),
            '&' => result.push_str(" e "),
            '→' | '—' | '–' => result.push_str(", "),
            '…' => result.push_str("..."),
            '.' | ',' | ';' | ':' | '!' | '?' | '-' | '(' | ')' | '\'' => result.push(c),
            c if c.is_alphanumeric() => result.push(c),
            _ => result.push(' '),
        }
        before = c;
    }
    result
}

/// Palavras de programação que o modelo tropeça ao ler, na grafia que ele fala certo.
const SPELLINGS: [(&str, &str); 18] = [
    ("api", "a pê í"),
    ("apis", "a pê ís"),
    ("cpu", "cê pê u"),
    ("gpu", "gê pê u"),
    ("url", "u érre éle"),
    ("json", "jêison"),
    ("readme", "ridmi"),
    ("test", "tést"),
    ("tests", "tésts"),
    ("ms", "milissegundos"),
    ("kb", "quilobytes"),
    ("mb", "megabytes"),
    ("gb", "gigabytes"),
    ("kg", "quilos"),
    ("km", "quilômetros"),
    ("vs", "versus"),
    ("etc", "etcétera"),
    ("ui", "u i"),
];

/// Troca o que o modelo não sabe ler: palavras de `SPELLINGS` e siglas sem vogais, como
/// "ts" e "html", que são soletradas.
fn pronounceable(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(char::is_alphabetic) {
        let (before, word) = rest.split_at(start);
        let (word, after) = word.split_at(word.find(|c: char| !c.is_alphabetic()).unwrap_or(word.len()));
        result.push_str(before);
        let lower = word.to_lowercase();
        let known = SPELLINGS.iter().find(|(written, _)| *written == lower);
        let consonants = lower.len() > 1
            && lower
                .bytes()
                .all(|b| b.is_ascii_lowercase() && !b"aeiou".contains(&b));
        if let Some((_, said)) = known {
            result.push_str(said);
        } else if consonants {
            let letters: Vec<_> = lower
                .bytes()
                .map(|letter| LETTERS[usize::from(letter - b'a')])
                .collect();
            result.push_str(&letters.join(" "));
        } else {
            result.push_str(word);
        }
        rest = after;
    }
    result + rest
}

/// Nomes das letras, com os acentos de que o modelo precisa.
const LETTERS: [&str; 26] = [
    "á", "bê", "cê", "dê", "é", "éfe", "gê", "agá", "í", "jota", "cá", "éle", "eme", "ene", "ó", "pê", "quê",
    "érre", "ésse", "tê", "u", "vê", "dábliu", "xis", "ípsilon", "zê",
];

/// Escreve os números por extenso: o modelo tropeça nos algarismos.
fn numbers(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        result.push_str(&rest[..start]);
        if result.ends_with(char::is_alphabetic) {
            result.push(' '); // "v2"
        }
        rest = &rest[start..];
        let (mut number, after) = digits(rest);
        rest = after;
        // "12.500" é doze mil e quinhentos; "0.101" e "1.97" são versões.
        let mut whole = number.to_owned();
        if number.len() <= 3 && !number.starts_with('0') {
            while let Some((group, after)) = rest.strip_prefix('.').map(digits).filter(|(g, _)| g.len() == 3)
            {
                whole.push_str(group);
                rest = after;
            }
        }
        number = &whole;
        result.push_str(&words(number));
        for (mark, name) in [('.', " ponto "), (',', " vírgula ")] {
            while let Some((part, after)) = rest.strip_prefix(mark).map(digits).filter(|(p, _)| !p.is_empty())
            {
                result.push_str(name);
                result.push_str(&words(part));
                rest = after;
            }
        }
        if rest.starts_with(char::is_alphabetic) {
            result.push(' '); // "10px"
        }
    }
    result + rest
}

fn digits(text: &str) -> (&str, &str) {
    text.split_at(text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len())
}

fn words(digits: &str) -> String {
    const ONES: [&str; 20] = [
        "zero",
        "um",
        "dois",
        "três",
        "quatro",
        "cinco",
        "seis",
        "sete",
        "oito",
        "nove",
        "dez",
        "onze",
        "doze",
        "treze",
        "quatorze",
        "quinze",
        "dezesseis",
        "dezessete",
        "dezoito",
        "dezenove",
    ];
    const TENS: [&str; 8] = [
        "vinte",
        "trinta",
        "quarenta",
        "cinquenta",
        "sessenta",
        "setenta",
        "oitenta",
        "noventa",
    ];
    const HUNDREDS: [&str; 9] = [
        "cento",
        "duzentos",
        "trezentos",
        "quatrocentos",
        "quinhentos",
        "seiscentos",
        "setecentos",
        "oitocentos",
        "novecentos",
    ];
    /// `name` é a parte já resolvida; o "e" só liga restos curtos: "mil e cem", "mil cento e um".
    fn join(name: String, rest: usize, small: bool) -> String {
        match (rest, small) {
            (0, _) => name,
            (_, true) => format!("{name} e {}", say(rest)),
            (_, false) => format!("{name} {}", say(rest)),
        }
    }
    fn say(n: usize) -> String {
        let short = |rest: usize| rest < 100 || (rest < 1000 && rest.is_multiple_of(100));
        match n {
            0..20 => ONES[n].to_owned(),
            20..100 => join(TENS[n / 10 - 2].to_owned(), n % 10, true),
            100 => "cem".to_owned(),
            101..1000 => join(HUNDREDS[n / 100 - 1].to_owned(), n % 100, true),
            1000..2000 => join("mil".to_owned(), n % 1000, short(n % 1000)),
            2000..1_000_000 => join(say(n / 1000) + " mil", n % 1000, short(n % 1000)),
            _ => {
                let name = if n < 2_000_000 { " milhão" } else { " milhões" };
                join(say(n / 1_000_000) + name, n % 1_000_000, short(n % 1_000_000))
            }
        }
    }
    let spelled = digits.len() > 9 || (digits.len() > 1 && digits.starts_with('0'));
    match digits.parse::<usize>() {
        Ok(number) if !spelled => say(number),
        _ => {
            let each = digits.bytes().map(|digit| ONES[usize::from(digit - b'0')]);
            each.collect::<Vec<_>>().join(" ")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(answer: &str) -> Vec<String> {
        parts(answer).into_iter().map(|part| part.text).collect()
    }

    #[test]
    fn splits_sentences_and_long_clauses() {
        let answer = "Pronto, senhor! Achei o erro. Era um ponto e vírgula, escondido há três dias, rindo da nossa cara.";
        assert_eq!(
            texts(answer),
            [
                "Pronto, senhor!",
                "Achei o erro.",
                "Era um ponto e vírgula,",
                "escondido há três dias,",
                "rindo da nossa cara."
            ]
        );
        assert_eq!(texts("Sim. Eu já corrigi isso."), ["Sim. Eu já corrigi isso."]);
    }

    /// O que já foi falado precisa continuar igual quando o resto da resposta chega.
    #[test]
    fn settled_parts_survive_the_rest_of_the_answer() {
        let answer = "Pronto, senhor! O total em `src/pedido.ts` ignorava 12.500 itens, e **ninguém** notou. Veja:\n\n1. Abri o [arquivo](https://x.dev/a)\n2. Somei tudo de novo\n\n| a | b |\n|---|---|\n| um | dois |\n\n```rust\nlet x = 1; // Fim. Aqui.\n```\n\nPosso seguir? Faltam 3 testes.";
        let texts = |parts: &[Part]| parts.iter().map(|part| part.text.clone()).collect::<Vec<_>>();
        let whole = parts(answer);
        let mut spoken = 0;
        for (end, _) in answer.char_indices() {
            let so_far = parts(&answer[..end]);
            // Quem fala nunca volta atrás.
            spoken = settled(&so_far).max(spoken);
            let given = spoken.min(so_far.len());
            assert_eq!(
                texts(&so_far[..given]),
                texts(&whole[..given]),
                "em {:?}",
                &answer[..end]
            );
        }
        assert!(spoken > 5);
        assert_eq!(settled(&[]), 0);
    }

    #[test]
    fn no_part_is_too_long_to_speak() {
        let answer = "palavra ".repeat(60);
        let parts = texts(&answer);
        assert!(parts.len() > 3);
        assert!(
            parts.iter().all(|part| letters(part) <= TOO_LONG + 20),
            "{parts:?}"
        );
    }

    #[test]
    fn skips_code_and_marks_the_end_of_blocks() {
        let found = parts("Rode:\n```sh\ncargo run\n```\n1. Abra o arquivo\n- Salve tudo");
        assert_eq!(texts("```\nfn a() {}\n```\n---\n***"), Vec::<String>::new());
        let found: Vec<_> = found
            .iter()
            .map(|part| (part.text.as_str(), part.ends_block))
            .collect();
        assert_eq!(
            found,
            [
                ("Rode:", true),
                ("um: Abra o arquivo.", true),
                ("Salve tudo.", true)
            ]
        );
    }

    #[test]
    fn speaks_paths_links_and_symbols() {
        assert_eq!(
            speakable(r"em `D:\DEV\app\src\main.rs`, certo"),
            "em main ponto érre ésse, certo"
        );
        assert_eq!(speakable("veja https://x.dev/a. ok"), "veja link. ok");
        assert_eq!(
            speakable("isto e/ou aquilo → 50% 🚀"),
            "isto e ou aquilo, cinquenta por cento"
        );
        assert_eq!(speakable("read_aloud (novo)..."), "read aloud (novo)...");
        assert_eq!(
            speakable("README.md e index.HTML"),
            "ridmi ponto eme dê e index ponto agá tê eme éle"
        );
        assert_eq!(
            speakable("em 30 ms, 2 MB"),
            "em trinta milissegundos, dois megabytes"
        );
        assert_eq!(speakable("três lápis, à é"), "três lápis, à é");
    }

    #[test]
    fn writes_numbers_in_words() {
        for (number, spoken) in [
            ("0", "zero"),
            ("21", "vinte e um"),
            ("100", "cem"),
            ("342", "trezentos e quarenta e dois"),
            ("1100", "mil e cem"),
            ("2026", "dois mil e vinte e seis"),
            ("12.500", "doze mil e quinhentos"),
            ("3,5", "três vírgula cinco"),
            ("1.97", "um ponto noventa e sete"),
            ("1.000.000", "um milhão"),
            ("007", "zero zero sete"),
            ("v2", "v dois"),
            ("10px.", "dez px."),
        ] {
            assert_eq!(numbers(number), spoken, "{number}");
        }
    }
}
