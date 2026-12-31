//! Comparação linha a linha para mostrar o que uma edição altera.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Same,
    Removed,
    Added,
}

/// Linhas seguidas do mesmo tipo, unidas por `\n`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub kind: Kind,
    pub text: String,
}

/// Acima disto a tabela ficaria grande demais; o trecho aparece como trocado por inteiro.
const MAX_CELLS: usize = 4_000_000;

pub fn diff(old: &str, new: &str) -> Vec<Block> {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&old[prefix..old.len() - suffix], &new[prefix..new.len() - suffix]);

    let mut lines: Vec<(Kind, &str)> = old[..prefix].iter().map(|line| (Kind::Same, *line)).collect();
    if a.len().saturating_mul(b.len()) > MAX_CELLS {
        lines.extend(a.iter().map(|line| (Kind::Removed, *line)));
        lines.extend(b.iter().map(|line| (Kind::Added, *line)));
    } else {
        lines.extend(middle(a, b));
    }
    lines.extend(old[old.len() - suffix..].iter().map(|line| (Kind::Same, *line)));
    group(&lines)
}

/// Maior subsequência comum: `common[i][j]` é o tamanho dela entre `a[i..]` e `b[j..]`.
fn middle<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(Kind, &'a str)> {
    let width = b.len() + 1;
    let mut common = vec![0u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            common[i * width + j] = if a[i] == b[j] {
                common[(i + 1) * width + j + 1] + 1
            } else {
                common[(i + 1) * width + j].max(common[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut lines = Vec::with_capacity(a.len() + b.len());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            lines.push((Kind::Same, a[i]));
            (i, j) = (i + 1, j + 1);
        } else if j == b.len() || (i < a.len() && common[(i + 1) * width + j] >= common[i * width + j + 1]) {
            lines.push((Kind::Removed, a[i]));
            i += 1;
        } else {
            lines.push((Kind::Added, b[j]));
            j += 1;
        }
    }
    lines
}

fn group(lines: &[(Kind, &str)]) -> Vec<Block> {
    lines
        .chunk_by(|a, b| a.0 == b.0)
        .map(|chunk| Block {
            kind: chunk[0].0,
            text: chunk.iter().map(|(_, line)| *line).collect::<Vec<_>>().join("\n"),
        })
        .collect()
}

pub fn count(blocks: &[Block], kind: Kind) -> usize {
    blocks
        .iter()
        .filter(|block| block.kind == kind)
        .map(|block| block.text.split('\n').count())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;

    fn kinds(old: &str, new: &str) -> Vec<(Kind, String)> {
        diff(old, new).into_iter().map(|b| (b.kind, b.text)).collect()
    }

    #[test]
    fn keeps_context_around_a_change() {
        assert_eq!(
            kinds("a\nb\nc", "a\nx\ny\nc"),
            [
                (Same, "a".into()),
                (Removed, "b".into()),
                (Added, "x\ny".into()),
                (Same, "c".into())
            ]
        );
    }

    #[test]
    fn finds_lines_kept_in_the_middle() {
        assert_eq!(
            kinds("1\nmeio\n2", "3\nmeio\n4"),
            [
                (Removed, "1".into()),
                (Added, "3".into()),
                (Same, "meio".into()),
                (Removed, "2".into()),
                (Added, "4".into())
            ]
        );
    }

    #[test]
    fn handles_empty_sides_and_counts_lines() {
        assert_eq!(kinds("", ""), []);
        let added = diff("", "a\n\nb\n");
        assert_eq!(added.len(), 1);
        assert_eq!(count(&added, Added), 3);
        assert_eq!(count(&added, Removed), 0);
        assert_eq!(count(&diff("a\na", "a"), Removed), 1);
    }
}
