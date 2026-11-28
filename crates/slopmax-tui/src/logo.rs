//! slopmax's mark in the sidebar, drawn with the kitty graphics protocol
//! where the terminal is known to draw its Unicode placeholders (Rex,
//! Ghostty, kitty).
//!
//! The image is sent once, with a virtual placement, and shown through
//! Unicode placeholders: cells holding U+10EEEE, with combining marks for
//! the cell's row and column of the image and the image's id as the
//! foreground color. They are cells like any other, so the frame diff,
//! scrolling and clearing handle them, and a frame never has to place the
//! image by cursor position.

use ratatui::buffer::Buffer;
use ratatui::style::Color;

/// The flat mark (`assets/icon/mark.svg`), 96 px square.
const MARK: &[u8] = include_bytes!("mark.png");
/// The image's id, as the placeholders' foreground color names it (24-bit,
/// so it needs no palette index).
pub const ID: u32 = 0x5A_17;
/// The cells it covers: 4 by 2 is square in a cell twice as tall as wide.
pub const COLUMNS: u16 = 4;
pub const ROWS: u16 = 2;

/// The placeholder character.
const PLACEHOLDER: char = '\u{10EEEE}';
/// The marks for row and column 0, 1, 2 …, as kitty's
/// `rowcolumn-diacritics.txt` lists them.
const DIACRITICS: [char; 5] = ['\u{0305}', '\u{030D}', '\u{030E}', '\u{0310}', '\u{0312}'];

/// What uploads the image and its virtual placement: the PNG in chunks of
/// at most 4096 bytes of base64, quietly (`q=2`), so the terminal writes
/// nothing back for crossterm to misread.
pub fn upload() -> String {
    let data = crate::terminal::base64(MARK);
    let chunks: Vec<&str> = data
        .as_bytes()
        .chunks(4096)
        .map(|c| std::str::from_utf8(c).unwrap_or_default())
        .collect();
    let mut out = String::with_capacity(data.len() + 64 * chunks.len());
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        if i == 0 {
            out.push_str(&format!(
                "\x1b_Ga=t,f=100,i={ID},q=2,m={more};{chunk}\x1b\\"
            ));
        } else {
            out.push_str(&format!("\x1b_Gm={more};{chunk}\x1b\\"));
        }
    }
    out.push_str(&format!(
        "\x1b_Ga=p,U=1,i={ID},c={COLUMNS},r={ROWS},q=2\x1b\\"
    ));
    out
}

/// What frees the image, as the screen is given back.
pub fn delete() -> String {
    format!("\x1b_Ga=d,d=I,i={ID},q=2\x1b\\")
}

/// Puts the mark's placeholders at `x`, `y`: `COLUMNS` by `ROWS` cells,
/// clipped to the buffer.
pub fn draw(buf: &mut Buffer, x: u16, y: u16) {
    let area = buf.area;
    let fg = Color::Rgb((ID >> 16) as u8, (ID >> 8) as u8, ID as u8);
    for row in 0..ROWS {
        for col in 0..COLUMNS {
            let (cx, cy) = (x + col, y + row);
            if cx >= area.right() || cy >= area.bottom() {
                continue;
            }
            let symbol: String = [
                PLACEHOLDER,
                DIACRITICS[row as usize],
                DIACRITICS[col as usize],
            ]
            .into_iter()
            .collect();
            buf[(cx, cy)].set_symbol(&symbol).set_fg(fg);
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;
    use ratatui::text::Span;

    use super::*;

    #[test]
    fn the_upload_is_chunked_and_ends_with_the_placement() {
        let sent = upload();
        assert!(sent.starts_with(&format!("\x1b_Ga=t,f=100,i={ID},q=2,m=")));
        for part in sent.split("\x1b\\").filter(|p| !p.is_empty()) {
            let payload = part.split_once(';').map_or("", |(_, p)| p);
            assert!(payload.len() <= 4096, "{}", payload.len());
        }
        assert!(sent.ends_with(&format!("\x1b_Ga=p,U=1,i={ID},c=4,r=2,q=2\x1b\\")));
        // The last chunk says no more follow.
        let last_chunk = sent.rsplit("\x1b_G").nth(1).unwrap();
        assert!(last_chunk.contains("m=0;"));
    }

    #[test]
    fn placeholders_are_one_cell_wide_and_carry_the_id_and_position() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        draw(&mut buf, 1, 1);
        let cell = &buf[(2, 2)];
        assert_eq!(cell.symbol(), "\u{10EEEE}\u{030D}\u{030D}");
        assert_eq!(Span::raw(cell.symbol()).width(), 1);
        assert_eq!(cell.fg, Color::Rgb(0, 0x5A, 0x17));
        // Clipped: row 1 of the mark falls off the bottom at y = 2.
        draw(&mut buf, 8, 2);
        assert_eq!(buf[(9, 2)].symbol(), "\u{10EEEE}\u{0305}\u{030D}");
    }
}
