//! 「ヘルプ → rviewer について」で出す機能の説明。文は `help.md` に置いて埋め込む。
//!
//! 読む記法は、見出し (`# `)、箇条書き (`- `)、段落だけ。1 行が 1 つの項目になり、空行は捨てる
//! (段落を途中で改行すると、別の項目になる)。

const SOURCE: &str = include_str!("help.md");

/// 行の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpKind {
    Heading,
    Bullet,
    Paragraph,
}

/// 説明の 1 行 (記法の印は除いてある)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpLine {
    pub kind: HelpKind,
    pub text: String,
}

/// 説明の行の並び。
pub fn lines() -> Vec<HelpLine> {
    parse(SOURCE)
}

fn parse(src: &str) -> Vec<HelpLine> {
    // `str::lines` は CRLF の `\r` も落とす
    src.lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (kind, text) = if let Some(t) = l.strip_prefix("# ") {
                (HelpKind::Heading, t)
            } else if let Some(t) = l.strip_prefix("- ") {
                (HelpKind::Bullet, t)
            } else {
                (HelpKind::Paragraph, l)
            };
            HelpLine {
                kind,
                text: text.to_owned(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_are_in_order() {
        let headings: Vec<String> = lines()
            .into_iter()
            .filter(|l| l.kind == HelpKind::Heading)
            .map(|l| l.text)
            .collect();
        assert_eq!(headings, ["機能概要", "使い方", "TIPS"]);
    }

    #[test]
    fn lines_are_not_empty_and_have_no_markup() {
        for l in lines() {
            let t = &l.text;
            assert!(!t.trim().is_empty());
            assert!(!t.starts_with('#') && !t.starts_with('-'), "{t}");
            assert!(!t.contains('`') && !t.contains("**"), "{t}");
        }
    }

    #[test]
    fn crlf_gives_the_same_lines() {
        let lf = SOURCE.replace("\r\n", "\n");
        assert_eq!(parse(&lf.replace('\n', "\r\n")), parse(&lf));
    }
}
