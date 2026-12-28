//! GitHub Release 的只读排版。只解释标题、列表、强调与代码；正文不能执行 HTML、
//! 加载远端图片或指定按钮目标。安装与外链只使用应用确定的版本。
use super::*;
use gpui::{FontWeight, HighlightStyle, StyledText};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Title,
    Heading,
    Bullet,
    Text,
    Code,
    Quote,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Strong,
    Code,
}

#[derive(Debug)]
pub(super) struct Paragraph {
    kind: Kind,
    text: SharedString,
    marks: Vec<(Range<usize>, Mark)>,
}

impl Paragraph {
    fn new(kind: Kind, line: &str) -> Self {
        if kind == Kind::Code {
            return Self {
                kind,
                text: line.to_string().into(),
                marks: vec![],
            };
        }
        let mut marks = Vec::new();
        let mut text = String::with_capacity(line.len());
        let mut rest = line;
        while let Some(pos) = rest.find(['*', '`']) {
            text.push_str(&rest[..pos]);
            rest = &rest[pos..];
            let (delimiter, mark) = if rest.starts_with("**") {
                ("**", Mark::Strong)
            } else if rest.starts_with('`') {
                ("`", Mark::Code)
            } else {
                text.push('*');
                rest = &rest[1..];
                continue;
            };
            rest = &rest[delimiter.len()..];
            if let Some(end) = rest.find(delimiter)
                && end > 0
            {
                let start = text.len();
                text.push_str(&rest[..end]);
                marks.push((start..text.len(), mark));
                rest = &rest[end + delimiter.len()..];
            } else {
                text.push_str(delimiter);
            }
        }
        text.push_str(rest);
        Self {
            kind,
            text: text.into(),
            marks,
        }
    }

    pub(super) fn render(&self, theme: &Theme) -> AnyElement {
        let c = theme::app_colors(theme.mode);
        let heading = matches!(self.kind, Kind::Title | Kind::Heading);
        let highlights = self.marks.iter().map(|(range, mark)| {
            let style = match mark {
                Mark::Strong => HighlightStyle {
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
                Mark::Code => HighlightStyle {
                    background_color: Some(c.surface_inset),
                    color: Some(c.foreground),
                    ..Default::default()
                },
            };
            (range.clone(), style)
        });
        h_flex()
            .w_full()
            .items_start()
            .px(tokens::pad_sheet())
            .gap(tokens::gap_item())
            .pb(tokens::gap_item())
            .pt(if heading { tokens::gap_item() } else { px(0.) })
            .text_size(tokens::text(if self.kind == Kind::Title {
                15.
            } else {
                13.
            }))
            .line_height(tokens::text(21.))
            .text_color(if heading {
                c.foreground
            } else {
                c.muted_foreground
            })
            .when(self.kind == Kind::Bullet, |el| {
                el.child(div().w(px(9.)).child("•"))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(heading, |el| el.font_weight(FontWeight::SEMIBOLD))
                    .when(self.kind == Kind::Quote, |el| {
                        el.border_l_2().border_color(c.border_strong).pl(px(8.))
                    })
                    .when(self.kind == Kind::Code, |el| {
                        el.bg(c.code_bg)
                            .text_color(c.foreground)
                            .font_family(theme.mono_font_family.clone())
                            .text_size(tokens::text(12.))
                            .rounded(tokens::radius())
                            .p(px(8.))
                    })
                    .child(StyledText::new(self.text.clone()).with_highlights(highlights)),
            )
            .into_any_element()
    }
}

pub(super) fn parse(markdown: &str) -> Vec<Paragraph> {
    let mut result = Vec::new();
    let mut fence = None;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some(marker) = fence {
            if trimmed.starts_with(marker) {
                fence = None;
            } else {
                result.push(Paragraph::new(Kind::Code, line));
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(&trimmed[..3]);
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        let heading = trimmed.trim_start_matches('#');
        let (kind, text) = if heading.len() < trimmed.len() && heading.starts_with(' ') {
            (
                if trimmed.len() - heading.len() <= 2 {
                    Kind::Title
                } else {
                    Kind::Heading
                },
                heading.trim(),
            )
        } else if let Some(text) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            (Kind::Bullet, text)
        } else if let Some(text) = trimmed.strip_prefix("> ") {
            (Kind::Quote, text)
        } else {
            (Kind::Text, trimmed)
        };
        result.push(Paragraph::new(kind, text));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_unicode_marks_code_and_inert_html() {
        let lines =
            parse("## 更新\n### 改进\n- **用户**可使用 `⌘K`\n```sh\n# 不当标题\n```\n<img src=x>");
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0].kind, Kind::Title);
        assert_eq!(lines[1].kind, Kind::Heading);
        assert_eq!(lines[2].kind, Kind::Bullet);
        assert_eq!(lines[2].text, "用户可使用 ⌘K");
        assert_eq!(&lines[2].text[lines[2].marks[0].0.clone()], "用户");
        assert_eq!(&lines[2].text[lines[2].marks[1].0.clone()], "⌘K");
        assert_eq!(lines[3].kind, Kind::Code);
        assert_eq!(lines[4].text, "<img src=x>");
    }

    #[test]
    fn malformed_markup_is_not_silently_deleted() {
        let lines = parse("A * B **C `D");
        assert_eq!(lines[0].text, "A * B **C `D");
    }
}
