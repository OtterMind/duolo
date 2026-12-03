//! 把 Agent 终端的 vt100 屏幕逐格画进 ratatui 的缓冲区。
//!
//! 以前用 tui-term 的 `PseudoTerminal`，它绑在 vt100 0.16 上；0.16 在缩窄终端、切开宽字符时会 panic，
//! 升级 vt100 后改成自己画。行为和 tui-term 一样：有字的格子写字，样式照搬；光标由 `pane` 自己处理。

use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::Widget;

/// 一个终端屏幕，画在给定的区域里；超出区域的行列不画。
#[derive(Debug)]
pub struct ScreenView<'a>(pub &'a vt100::Screen);

impl Widget for ScreenView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        for row in 0..area.height {
            for col in 0..area.width {
                if let Some(cell) = self.0.cell(row, col) {
                    fill(cell, &mut buf[(area.x + col, area.y + row)]);
                }
            }
        }
    }
}

fn fill(cell: &vt100::Cell, out: &mut Cell) {
    if cell.has_contents() {
        out.set_symbol(cell.contents());
    }
    let mut modifier = Modifier::empty();
    for (on, m) in [
        (cell.bold(), Modifier::BOLD),
        (cell.italic(), Modifier::ITALIC),
        (cell.underline(), Modifier::UNDERLINED),
        (cell.inverse(), Modifier::REVERSED),
        (cell.dim(), Modifier::DIM),
    ] {
        if on {
            modifier |= m;
        }
    }
    out.set_style(Style::reset().fg(color(cell.fgcolor())).bg(color(cell.bgcolor())).add_modifier(modifier));
}

fn color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use super::*;

    fn render(rows: u16, cols: u16, input: &str) -> Buffer {
        let nz = |n| NonZeroU16::new(n).unwrap();
        let mut parser = vt100::Parser::new(nz(rows), nz(cols), 0);
        parser.process(input.as_bytes());
        let area = Rect::new(0, 0, cols, rows);
        let mut buf = Buffer::empty(area);
        ScreenView(parser.screen()).render(area, &mut buf);
        buf
    }

    #[test]
    fn copies_text_and_styles() {
        let buf = render(2, 10, "a\x1b[1;31mb\x1b[0m\r\n\x1b[7mc");
        assert_eq!(buf[(0, 0)].symbol(), "a");
        assert_eq!(buf[(1, 0)].symbol(), "b");
        assert_eq!(buf[(1, 0)].fg, Color::Indexed(1));
        assert!(buf[(1, 0)].modifier.contains(Modifier::BOLD));
        assert!(buf[(0, 1)].modifier.contains(Modifier::REVERSED));
        assert_eq!(buf[(5, 0)].symbol(), " ", "空格子保持空白");
    }

    #[test]
    fn wide_characters_take_their_first_cell() {
        let buf = render(1, 10, "中b");
        assert_eq!(buf[(0, 0)].symbol(), "中");
        assert_eq!(buf[(2, 0)].symbol(), "b");
    }

    #[test]
    fn rows_and_columns_outside_the_area_are_skipped() {
        let mut parser = vt100::Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(20).unwrap(), 0);
        parser.process(b"0123456789abcdef");
        let area = Rect::new(2, 1, 4, 1);
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        ScreenView(parser.screen()).render(area, &mut buf);
        assert_eq!(buf[(2, 1)].symbol(), "0");
        assert_eq!(buf[(5, 1)].symbol(), "3");
        assert_eq!(buf[(6, 1)].symbol(), " ");
    }
}
