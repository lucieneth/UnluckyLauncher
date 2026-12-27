pub(crate) mod backdrop;
pub(crate) mod card_row;
pub mod clipped_element;
pub mod controls;
pub mod content_list;
pub(crate) mod covers;
pub(crate) mod depth;
pub(crate) mod skeleton;
pub(crate) mod palette;
pub mod error_alert;
pub(crate) mod fluid_menu;
pub(crate) mod title_menu;
pub mod generic_title_bar;
pub mod instance_dropdown;
pub mod instance_list;
pub(crate) mod instance_tools;
pub mod main_title_bar;
pub mod menu;
pub(crate) mod motion;
pub mod named_dropdown;
pub(crate) mod empty_state;
pub(crate) mod notification_bell;
pub mod pack_contents;
pub mod page_path;
pub(crate) mod sidebar_avatar;
pub(crate) mod skin_sprite;
pub(crate) mod snow;
pub mod player_model;
pub mod player_model_widget;
pub mod path_label;
pub mod progress_bar;
pub mod readonly_text_field;
pub mod reorderable;
pub mod side_panel;
pub mod responsive_grid;
pub mod search_helper;
pub(crate) mod section;
pub mod setting_component;
pub mod select;
pub mod shrinking_text;
pub(crate) mod window_area;

pub fn create_styled_text(text: &schema::text_component::FlatTextComponent, grayscale: bool) -> gpui::StyledText {
    gpui::StyledText::new(&text.content)
        .with_highlights(text.runs.iter().map(|run| {
            (
                run.range.clone(),
                gpui::HighlightStyle {
                    color: run.style.colour.map(|rgb| {
                        let hsla: gpui::Hsla = gpui::rgb(rgb).into();
                        if grayscale {
                            hsla.grayscale()
                        } else {
                            hsla
                        }
                    }),
                    font_weight: run.style.bold.map(|bold| {
                        if bold {
                            gpui::FontWeight::BOLD
                        } else {
                            gpui::FontWeight::NORMAL
                        }
                    }),
                    font_style: run.style.italic.map(|italic| {
                        if italic {
                            gpui::FontStyle::Normal
                        } else {
                            gpui::FontStyle::Italic
                        }
                    }),
                    background_color: None,
                    underline: run.style.underlined.map(|underline| {
                        if underline {
                            gpui::UnderlineStyle::default()
                        } else {
                            gpui::UnderlineStyle { thickness: gpui::px(1.0), ..Default::default() }
                        }
                    }),
                    strikethrough: run.style.strikethrough.map(|strikethrough| {
                        if strikethrough {
                            gpui::StrikethroughStyle::default()
                        } else {
                            gpui::StrikethroughStyle { thickness: gpui::px(1.0), ..Default::default() }
                        }
                    }),
                    fade_out: None,
                }
            )
        }))
}

/// Joins text onto one line: every stretch of whitespace becomes a single space and the ends are
/// trimmed. The styled ranges are moved along with the text.
fn collapse_whitespace<T>(text: &str, runs: Vec<(std::ops::Range<usize>, T)>) -> (String, Vec<(std::ops::Range<usize>, T)>) {
    let mut out = String::with_capacity(text.len());
    let mut offsets = vec![0; text.len() + 1];
    let mut space_pending = false;
    for (index, c) in text.char_indices() {
        if c.is_whitespace() {
            space_pending = !out.is_empty();
        } else if std::mem::take(&mut space_pending) {
            out.push(' ');
        }
        offsets[index] = out.len();
        if !c.is_whitespace() {
            out.push(c);
        }
    }
    offsets[text.len()] = out.len();
    let runs = runs.into_iter()
        .map(|(range, style)| (offsets[range.start]..offsets[range.end], style))
        .filter(|(range, _)| !range.is_empty())
        .collect();
    (out, runs)
}

/// Like [`create_styled_text`], for places with room for one line only.
pub(crate) fn create_styled_line(text: &schema::text_component::FlatTextComponent, grayscale: bool) -> gpui::StyledText {
    let runs = text.runs.iter().map(|run| (run.range.clone(), run.style.clone())).collect();
    let (content, runs) = collapse_whitespace(&text.content, runs);
    create_styled_text(&schema::text_component::FlatTextComponent {
        content,
        runs: runs.into_iter().map(|(range, style)| schema::text_component::TextComponentRun { range, style }).collect(),
    }, grayscale)
}

/// Splits a name with Minecraft's `\u{a7}` formatting codes into plain text and highlighted ranges.
fn parse_section_codes(text: &str) -> (String, Vec<(std::ops::Range<usize>, gpui::HighlightStyle)>) {
    const COLOURS: [u32; 16] = [
        0x000000, 0x0000AA, 0x00AA00, 0x00AAAA, 0xAA0000, 0xAA00AA, 0xFFAA00, 0xAAAAAA,
        0x555555, 0x5555FF, 0x55FF55, 0x55FFFF, 0xFF5555, 0xFF55FF, 0xFFFF55, 0xFFFFFF,
    ];

    let mut plain = String::with_capacity(text.len());
    let mut runs = Vec::new();
    let mut style = gpui::HighlightStyle::default();
    let mut run_start = 0;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{a7}' {
            plain.push(c);
            continue;
        }
        let Some(code) = chars.next() else { break };
        if plain.len() > run_start && style != gpui::HighlightStyle::default() {
            runs.push((run_start..plain.len(), style));
        }
        run_start = plain.len();
        match code.to_ascii_lowercase() {
            code @ ('0'..='9' | 'a'..='f') => {
                let index = code.to_digit(16).unwrap_or(15) as usize;
                // A colour code also resets bold, italic and the rest.
                style = gpui::HighlightStyle { color: Some(gpui::rgb(COLOURS[index]).into()), ..Default::default() };
            },
            'l' => style.font_weight = Some(gpui::FontWeight::BOLD),
            'o' => style.font_style = Some(gpui::FontStyle::Italic),
            'n' => style.underline = Some(gpui::UnderlineStyle { thickness: gpui::px(1.0), ..Default::default() }),
            'm' => style.strikethrough = Some(gpui::StrikethroughStyle { thickness: gpui::px(1.0), ..Default::default() }),
            'r' => style = gpui::HighlightStyle::default(),
            _ => {},
        }
    }
    if plain.len() > run_start && style != gpui::HighlightStyle::default() {
        runs.push((run_start..plain.len(), style));
    }
    (plain, runs)
}

/// A name with `\u{a7}` codes shown in the colours it would have in the game. Colours too close to
/// the background are nudged so the name stays readable.
pub(crate) fn section_code_text(text: &str, grayscale: bool, theme: &gpui_component::Theme) -> gpui::StyledText {
    let (plain, runs) = parse_section_codes(text);
    let (plain, mut runs) = collapse_whitespace(&plain, runs);
    for (_, style) in &mut runs {
        if let Some(colour) = &mut style.color {
            colour.l = if theme.is_dark() { colour.l.max(0.62) } else { colour.l.min(0.42) };
            if grayscale {
                *colour = colour.grayscale();
            }
        }
    }
    gpui::StyledText::new(plain).with_highlights(runs)
}

#[cfg(test)]
mod tests {
    use super::{collapse_whitespace, parse_section_codes};

    #[test]
    fn whitespace_collapses_and_runs_follow() {
        let text = "  \u{17e}lut\u{fd}\n\n   text  ";
        let end = text.find('\n').unwrap();
        let (line, runs) = collapse_whitespace(text, vec![(0..end, 'a'), (end..end + 4, 'b'), (end + 5..text.len(), 'c')]);
        assert_eq!(line, "\u{17e}lut\u{fd} text");
        let parts: Vec<_> = runs.iter().map(|(range, style)| (&line[range.clone()], *style)).collect();
        assert_eq!(parts, vec![("\u{17e}lut\u{fd}", 'a'), ("text", 'c')]);
        assert_eq!(collapse_whitespace(" \n ", vec![(0..3, 'a')]), (String::new(), vec![]));
    }

    #[test]
    fn section_codes_become_runs() {
        let (plain, runs) = parse_section_codes("\u{a7}bAqua\u{a7}l Bold\u{a7}r end");
        assert_eq!(plain, "Aqua Bold end");
        assert_eq!(runs.iter().map(|(range, _)| range.clone()).collect::<Vec<_>>(), vec![0..4, 4..9]);
        assert_eq!(runs[1].1.font_weight, Some(gpui::FontWeight::BOLD));
        assert_eq!(runs[1].1.color, runs[0].1.color);
    }

    #[test]
    fn odd_section_codes_do_not_break() {
        assert_eq!(parse_section_codes("name\u{a7}").0, "name");
        assert_eq!(parse_section_codes("\u{a7}k\u{a7}z\u{17e}lu\u{165}").0, "\u{17e}lu\u{165}");
        assert!(parse_section_codes("plain").1.is_empty());
    }
}
