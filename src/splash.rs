use crate::ui::{Line, Style, fit};

const LOGO: &str = include_str!("../assets/logo.txt");
const SHADES: &[u8] = b" .:-=+*#%@";

fn line(text: impl Into<String>, style: Style) -> Line {
    Line {
        text: text.into(),
        style,
    }
}

pub fn render(width: usize, height: usize, status: &str) -> Vec<Line> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let source: Vec<_> = LOGO.lines().map(str::as_bytes).collect();
    let source_width = source.iter().map(|row| row.len()).max().unwrap_or(1);
    let source_height = source.len().max(1);
    let scale = (width.saturating_sub(4) as f64 / source_width as f64)
        .min(height.saturating_sub(6) as f64 / source_height as f64)
        .min(1.0);
    let art_width = (source_width as f64 * scale) as usize;
    let art_height = (source_height as f64 * scale) as usize;
    let mut content = Vec::new();
    if !source.is_empty() && art_width > 0 && art_height > 0 {
        let left = " ".repeat((width - art_width) / 2);
        for y in 0..art_height {
            let mut row = left.clone();
            for x in 0..art_width {
                // Average character densities when shrinking, so thin wing
                // edges survive instead of being skipped by point sampling.
                let mut total = 0;
                let mut count = 0;
                for source_row in
                    &source[y * source_height / art_height..(y + 1) * source_height / art_height]
                {
                    for sx in x * source_width / art_width..(x + 1) * source_width / art_width {
                        let pixel = source_row.get(sx).copied().unwrap_or(b' ');
                        total += SHADES.iter().position(|shade| *shade == pixel).unwrap_or(0);
                        count += 1;
                    }
                }
                row.push(SHADES[(total + count / 2) / count] as char);
            }
            content.push(line(row, Style::Normal));
        }
        content.push(line("", Style::Normal));
    }
    for (text, style) in [
        (
            format!("LTaskMgr {}", env!("CARGO_PKG_VERSION")),
            Style::Header,
        ),
        (
            format!("编译时间：{}", env!("LTASKMGR_BUILD_TIME_UTC")),
            Style::Normal,
        ),
        (String::new(), Style::Normal),
        (status.into(), Style::Normal),
        ("q / Ctrl+C 退出".into(), Style::Muted),
    ] {
        let clipped = fit(&text, width);
        let used = unicode_width::UnicodeWidthStr::width(clipped.trim_end());
        content.push(line(
            format!("{}{}", " ".repeat((width - used) / 2), clipped.trim_end()),
            style,
        ));
    }
    let top = height.saturating_sub(content.len()) / 2;
    let mut rows = vec![line("", Style::Normal); top];
    rows.extend(content.into_iter().take(height - top));
    rows.resize(height, line("", Style::Normal));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn logo_and_caption_fit_tiny_and_resized_terminals() {
        for (width, height) in [
            (0, 0),
            (0, 8),
            (1, 1),
            (3, 2),
            (20, 8),
            (60, 16),
            (80, 24),
            (110, 40),
            (200, 60),
        ] {
            let rows = render(width, height, "正在采集首个快照…");
            assert_eq!(rows.len(), if width == 0 { 0 } else { height });
            assert!(rows.iter().all(|row| row.text.width() <= width));
            if width >= 60 && height >= 16 {
                assert!(rows.iter().any(|row| row.text.contains("LTaskMgr")));
                assert!(rows.iter().any(|row| row.text.contains("编译时间：")));
                assert!(rows.iter().any(|row| row.text.contains("正在采集首个快照")));
                assert!(
                    rows.iter()
                        .filter(
                            |row| matches!(row.style, Style::Normal) && !row.text.trim().is_empty()
                        )
                        .count()
                        > 3
                );
            }
        }
    }
}
