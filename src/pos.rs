//! UTF-8 byte offsets and LSP UTF-16 positions.

/// LSP position: zero-based line and UTF-16 column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspPosition {
    pub line: u32,
    pub character: u32,
}

/// Convert a UTF-8 byte offset into an LSP UTF-16 position.
pub fn offset_to_position(text: &str, offset: usize) -> LspPosition {
    let offset = offset.min(text.len());
    let mut line = 0u32;
    let mut character = 0u32;
    for (i, ch) in text.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += ch.len_utf16() as u32;
        }
    }
    LspPosition { line, character }
}

/// Convert an LSP UTF-16 position into a UTF-8 byte offset.
pub fn position_to_offset(text: &str, line: u32, character: u32) -> usize {
    let mut current_line = 0u32;
    let mut line_start = 0usize;
    if line > 0 {
        for (i, ch) in text.char_indices() {
            if ch == '\n' {
                current_line += 1;
                if current_line == line {
                    line_start = i + 1;
                    break;
                }
            }
        }
        if current_line < line {
            return text.len();
        }
    }

    let mut utf16 = 0u32;
    for (i, ch) in text[line_start..].char_indices() {
        if ch == '\n' || utf16 >= character {
            return line_start + i;
        }
        utf16 += ch.len_utf16() as u32;
        if utf16 >= character {
            return line_start + i + ch.len_utf8();
        }
    }
    text.len()
}

/// Convert an LSP UTF-16 position into a character-counted editor position.
/// gpui-component columns count Unicode scalar values, not UTF-16 code units.
pub fn lsp_to_char_position(text: &str, line: u32, character: u32) -> (u32, u32) {
    let offset = position_to_offset(text, line, character);
    let mut char_line = 0u32;
    let mut char_col = 0u32;
    for (i, ch) in text.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            char_line += 1;
            char_col = 0;
        } else {
            char_col += 1;
        }
    }
    (char_line, char_col)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_round_trip() {
        let text = "fn main() {\n    return 0;\n}\n";
        let pos = offset_to_position(text, 16);
        assert_eq!(pos.line, 1);
        assert_eq!(pos.character, 4);
        assert_eq!(position_to_offset(text, pos.line, pos.character), 16);
    }

    #[test]
    fn utf16_counts_non_bmp() {
        let text = "a😀b";
        // 😀 is U+1F600, two UTF-16 units, four UTF-8 bytes.
        let pos = offset_to_position(text, 1);
        assert_eq!(pos.character, 1);
        let after = offset_to_position(text, 5);
        assert_eq!(after.character, 3);
        assert_eq!(position_to_offset(text, 0, 3), 5);
    }

    #[test]
    fn lsp_utf16_maps_to_char_columns() {
        let text = "x😀y";
        let (line, col) = lsp_to_char_position(text, 0, 3);
        assert_eq!((line, col), (0, 2));
    }
}
