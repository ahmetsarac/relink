//! Editörün ekrandan bağımsız metin işlemleri: kelime sınırları, satırları içeri/dışarı
//! alma, yorum satırı, arama. Hepsi bayt konumlarıyla çalışır; kolayca test edilir.

use std::ops::Range;

/// Tab'ın eklediği girinti.
pub const INDENT: &str = "    ";
const COMMENT: &str = "--";

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// ⌥←: önceki kelimenin başı (aradaki boşluk ve işaretler atlanır).
pub fn word_left(text: &str, offset: usize) -> usize {
    let before = &text[..offset];
    let trimmed = before.trim_end_matches(|ch| !is_word(ch));
    trimmed.trim_end_matches(is_word).len()
}

/// ⌥→: sonraki kelimenin sonu.
pub fn word_right(text: &str, offset: usize) -> usize {
    let after = &text[offset..];
    let trimmed = after.trim_start_matches(|ch| !is_word(ch));
    text.len() - trimmed.trim_start_matches(is_word).len()
}

/// Tek bir değişiklik: aralığın yerine metin.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: &'static str,
}

/// Seçimin dokunduğu satırlar. Seçim bir satırın tam başında bitiyorsa o satır sayılmaz
/// (satırlar fareyle seçilince öyle biter).
fn selected_lines(text: &str, selection: &Range<usize>) -> Vec<Range<usize>> {
    let mut start = text[..selection.start].rfind('\n').map_or(0, |ix| ix + 1);
    let mut lines = Vec::new();
    loop {
        let end = text[start..].find('\n').map_or(text.len(), |ix| start + ix);
        lines.push(start..end);
        start = end + 1;
        if end == text.len() || start >= selection.end {
            return lines;
        }
    }
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn indent_width(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Tab: seçili (boş olmayan) satırları bir adım içeri alır.
pub fn indent(text: &str, selection: &Range<usize>) -> Vec<Edit> {
    selected_lines(text, selection)
        .into_iter()
        .filter(|line| !is_blank(&text[line.clone()]))
        .map(|line| Edit {
            range: line.start..line.start,
            text: INDENT,
        })
        .collect()
}

/// ⇧Tab: satırları bir adım dışarı alır (en fazla girinti kadar).
pub fn outdent(text: &str, selection: &Range<usize>) -> Vec<Edit> {
    selected_lines(text, selection)
        .into_iter()
        .filter_map(|line| {
            let content = &text[line.clone()];
            let remove = if content.starts_with('\t') {
                1
            } else {
                content
                    .bytes()
                    .take(INDENT.len())
                    .take_while(|byte| *byte == b' ')
                    .count()
            };
            (remove > 0).then(|| Edit {
                range: line.start..line.start + remove,
                text: "",
            })
        })
        .collect()
}

/// ⌘/: satırların hepsi yorumsa yorumu kaldırır, değilse hepsini yorum yapar.
pub fn toggle_comment(text: &str, selection: &Range<usize>) -> Vec<Edit> {
    let mut lines = selected_lines(text, selection);
    if lines.iter().any(|line| !is_blank(&text[line.clone()])) {
        lines.retain(|line| !is_blank(&text[line.clone()]));
    }
    let commented = lines
        .iter()
        .all(|line| text[line.clone()].trim_start().starts_with(COMMENT));
    if commented {
        return lines
            .into_iter()
            .map(|line| {
                let start = line.start + indent_width(&text[line.clone()]);
                let mut end = start + COMMENT.len();
                if text[end..line.end].starts_with(' ') {
                    end += 1;
                }
                Edit {
                    range: start..end,
                    text: "",
                }
            })
            .collect();
    }
    // İşaretler alt alta dursun: en az girintili satırın hizasına.
    let column = lines
        .iter()
        .map(|line| indent_width(&text[line.clone()]))
        .min()
        .unwrap_or(0);
    lines
        .into_iter()
        .map(|line| Edit {
            range: line.start + column..line.start + column,
            text: "-- ",
        })
        .collect()
}

/// Sıralı, çakışmayan değişiklikleri uygular; seçimi de yeni metne taşır.
pub fn apply(text: &str, edits: &[Edit], selection: &Range<usize>) -> (String, Range<usize>) {
    let mut result = text.to_string();
    for edit in edits.iter().rev() {
        result.replace_range(edit.range.clone(), edit.text);
    }
    // `sticky`: tam konumun üstüne eklenen metin seçimin içinde kalsın (seçimin başı).
    let shift = |offset: usize, sticky: bool| {
        let mut shifted = offset;
        for edit in edits {
            if edit.range.start > offset || (sticky && edit.range.start == offset) {
                break;
            }
            let removed = edit.range.end.min(offset) - edit.range.start;
            shifted = shifted - removed + edit.text.len();
        }
        shifted
    };
    let moved = if selection.is_empty() {
        let cursor = shift(selection.start, false);
        cursor..cursor
    } else {
        shift(selection.start, true)..shift(selection.end, false)
    };
    (result, moved)
}

/// `query`'nin geçtiği yerler (büyük/küçük harf ayırmadan, çakışmadan).
pub fn find_all(text: &str, query: &str) -> Vec<Range<usize>> {
    let fold = |ch: char| ch.to_lowercase().next().unwrap_or(ch);
    let query: Vec<char> = query.chars().map(fold).collect();
    if query.is_empty() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text.char_indices().map(|(ix, ch)| (ix, fold(ch))).collect();
    let mut found = Vec::new();
    let mut ix = 0;
    while ix + query.len() <= chars.len() {
        let end = ix + query.len();
        if chars[ix..end].iter().map(|(_, ch)| ch).eq(query.iter()) {
            let stop = chars.get(end).map_or(text.len(), |(offset, _)| *offset);
            found.push(chars[ix].0..stop);
            ix = end;
        } else {
            ix += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        operation: fn(&str, &Range<usize>) -> Vec<Edit>,
        text: &str,
        selection: Range<usize>,
    ) -> (String, Range<usize>) {
        apply(text, &operation(text, &selection), &selection)
    }

    #[test]
    fn words() {
        let text = "select müşteri_id, x";
        assert_eq!(word_right(text, 0), 6);
        let end = text.find(',').unwrap();
        assert_eq!(word_right(text, 6), end);
        assert_eq!(word_left(text, end), 7);
        assert_eq!(word_left(text, 7), 0);
        assert_eq!(word_left(text, 0), 0);
        assert_eq!(word_right(text, text.len()), text.len());
    }

    #[test]
    fn indents_selected_lines() {
        let text = "a\n\nb\nc";
        // `a` ile `b` seçili; son satıra dokunulmaz.
        let (indented, selection) = run(indent, text, 0..5);
        assert_eq!(indented, "    a\n\n    b\nc");
        assert_eq!(&indented[selection.clone()], "    a\n\n    b\n");
        let (back, selection) = run(outdent, &indented, selection);
        assert_eq!(back, text);
        assert_eq!(selection, 0..5);
        assert_eq!(run(outdent, "\tx\n  y", 0..5).0, "x\ny");
        // İmleç silinen girintinin içindeyse satır başına gelir.
        assert_eq!(run(outdent, "    x", 2..2), ("x".into(), 0..0));
    }

    #[test]
    fn toggles_comments() {
        let text = "select 1\n  from t";
        let (commented, selection) = run(toggle_comment, text, 0..text.len());
        assert_eq!(commented, "-- select 1\n--   from t");
        assert_eq!(selection, 0..commented.len());
        assert_eq!(run(toggle_comment, &commented, selection).0, text);
        // Biri yorum değilse hepsi yorum olur.
        assert_eq!(run(toggle_comment, "--a\nb", 0..5).0, "-- --a\n-- b");
        // Tek satır, imleç yerinde kalır.
        assert_eq!(
            run(toggle_comment, "select", 3..3),
            ("-- select".into(), 6..6)
        );
        assert_eq!(run(toggle_comment, "", 0..0), ("-- ".into(), 3..3));
    }

    #[test]
    fn finds_ignoring_case() {
        assert_eq!(
            find_all("Order ORDER border", "order"),
            [0..5, 6..11, 13..18]
        );
        assert_eq!(find_all("aaa", "aa"), [0..2]);
        assert_eq!(find_all("ŞEHİR şehir", "şeh").len(), 2);
        assert!(find_all("x", "").is_empty());
    }
}
