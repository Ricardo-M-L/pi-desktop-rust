use super::{CellPos, Terminal};
use vt100::Screen;

// Use half-open terminal-cell coordinates. Wide continuation cells inherit the
// kind of their leading cell, even when a word crosses a soft wrap.
fn cell_kind(screen: &Screen, (row, mut col): CellPos) -> Kind {
    let mut cell = screen.cell(row, col);
    if col > 0 && cell.is_some_and(|c| c.is_wide_continuation()) {
        col -= 1;
        cell = screen.cell(row, col);
    }
    // A double-width glyph wrapping from the final column leaves an unused
    // cell. The logical line contains no space at that boundary.
    let (rows, cols) = screen.size();
    if col + 1 == cols
        && row + 1 < rows
        && screen.row_wrapped(row)
        && cell.is_some_and(|c| !c.has_contents() && !c.is_wide_continuation())
        && screen.cell(row + 1, 0).is_some_and(vt100::Cell::is_wide)
    {
        return Kind::Word;
    }
    match cell.map(vt100::Cell::contents) {
        Some("" | " ") | None => Kind::Space,
        Some(s) if " ()[]{}',\"`".contains(s) => Kind::Separator,
        Some(_) => Kind::Word,
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Space,
    Separator,
    Word,
}
fn range(screen: &Screen, at: CellPos, line: bool) -> (CellPos, CellPos) {
    let (rows, cols) = screen.size();
    let mut first = at.0;
    let mut last = at.0;
    while first > 0 && screen.row_wrapped(first - 1) {
        first -= 1;
    }
    while last + 1 < rows && screen.row_wrapped(last) {
        last += 1;
    }
    if line {
        return ((first, 0), (last, cols));
    }
    let width = usize::from(cols);
    let point = |n: usize| (first + (n / width) as u16, (n % width) as u16);
    let i = usize::from(at.0 - first) * width + usize::from(at.1);
    let limit = usize::from(last - first + 1) * width;
    let kind = cell_kind(screen, at);
    // A separator under the pointer belongs to the adjacent word, as in xterm.
    let extends = |p| {
        if kind == Kind::Space {
            cell_kind(screen, p) == Kind::Space
        } else {
            cell_kind(screen, p) == Kind::Word
        }
    };
    let mut left = i;
    let mut right = i;
    while left > 0 && extends(point(left - 1)) {
        left -= 1;
    }
    while right + 1 < limit && extends(point(right + 1)) {
        right += 1;
    }
    let (r, c) = point(right);
    (point(left), (r, c + 1))
}

impl Terminal {
    pub(crate) fn select_at(&mut self, at: CellPos, logical_line: bool) {
        let selection = {
            let parser = self.parser.lock().unwrap_or_else(|err| err.into_inner());
            range(parser.screen(), at, logical_line)
        };
        self.clear_selection();
        self.selection = Some(selection);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn select_word_and_line_at_a_wide_continuation_across_a_wrap() {
        let mut parser = vt100::Parser::new(5, 8, 0);
        parser.process("one [界好ok] two\r\nnext".as_bytes());
        let screen = parser.screen();
        for (at, line, expected) in [
            ((0, 6), false, "界好ok"),
            ((1, 1), false, "界好ok"),
            ((1, 2), true, "one [界好ok] two"),
        ] {
            let ((a, b), (c, d)) = range(screen, at, line);
            assert_eq!(screen.contents_between(a, b, c, d), expected);
        }
    }
}
