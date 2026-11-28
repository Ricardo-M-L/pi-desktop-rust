//! Search one logical line at a time. Folded UTF-8 offsets are translated to
//! terminal cells only for the chosen occurrence, including double-width cells.
use super::CellPos;
use vt100::Screen;

type Position = (usize, usize);
pub(super) type Anchor = Position;

#[derive(Clone, Copy)]
struct Hit {
    anchor: Anchor,
    from: Position,
    to: Position,
    index: usize,
}

pub(super) struct Selection {
    pub index: usize,
    pub total: usize,
    pub anchor: Anchor,
    pub cells: (CellPos, CellPos),
    pub overflow_text: Option<String>,
}

fn row_in_view(screen: &mut Screen, max: usize, at: usize) -> u16 {
    screen.set_scrollback(max.saturating_sub(at));
    (at - (max - screen.scrollback())) as u16
}

fn column(screen: &Screen, row: u16, offset: usize, end: bool) -> u16 {
    let cols = screen.size().1;
    let mut bytes = 0;
    for col in 0..cols {
        let Some(cell) = screen.cell(row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let text = if cell.has_contents() {
            cell.contents()
        } else {
            " "
        };
        bytes += text
            .chars()
            .flat_map(char::to_lowercase)
            .map(char::len_utf8)
            .sum::<usize>();
        if bytes > offset || (end && bytes == offset) {
            return if end {
                (col + 1 + u16::from(cell.is_wide())).min(cols)
            } else {
                col
            };
        }
    }
    cols
}

pub(super) fn select(
    screen: &mut Screen,
    query: &str,
    reverse: bool,
    previous: Option<Anchor>,
) -> Option<Selection> {
    let needle = query.to_lowercase();
    if needle.is_empty() {
        return None;
    }
    let old = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    let max = screen.scrollback();
    let (rows, cols) = screen.size();
    let height = usize::from(rows);
    let mut line = String::new();
    let mut offsets: Vec<(usize, usize)> = Vec::new();
    let (mut wrap, mut next, mut count) = (None, None, 0);
    for top in (0..max + height).step_by(height) {
        screen.set_scrollback(max.saturating_sub(top));
        let actual = max - screen.scrollback();
        for (r, row) in screen.rows(0, cols).enumerate().skip(top - actual) {
            let at = actual + r;
            offsets.push((at, line.len()));
            line.push_str(&row.to_lowercase());
            if screen.row_wrapped(r as u16) && at + 1 < max + height {
                continue;
            }
            for (offset, _) in line.match_indices(&needle) {
                let anchor = (offsets[0].0, offset);
                count += 1;
                let adjacent = previous
                    .is_none_or(|p| if reverse { anchor < p } else { anchor > p })
                    && (reverse || next.is_none());
                if adjacent || reverse || wrap.is_none() {
                    let point = |byte, end| {
                        let i =
                            offsets.partition_point(
                                |&(_, start)| if end { start < byte } else { start <= byte },
                            ) - 1;
                        (offsets[i].0, byte - offsets[i].1)
                    };
                    let hit = Hit {
                        anchor,
                        from: point(offset, false),
                        to: point(offset + needle.len(), true),
                        index: count,
                    };
                    if reverse || wrap.is_none() {
                        wrap = Some(hit);
                    }
                    if adjacent {
                        next = Some(hit);
                    }
                }
            }
            line.clear();
            offsets.clear();
        }
    }
    let Some(hit) = next.or(wrap) else {
        screen.set_scrollback(old);
        return None;
    };
    let from_row = row_in_view(screen, max, hit.from.0);
    let from_col = column(screen, from_row, hit.from.1, false);
    let to_row = row_in_view(screen, max, hit.to.0);
    let to_col = column(screen, to_row, hit.to.1, true);
    let overflow_text = (hit.to.0 - hit.from.0 >= height).then(|| {
        let mut text = String::new();
        for at in hit.from.0..=hit.to.0 {
            let row = row_in_view(screen, max, at);
            let first = if at == hit.from.0 { from_col } else { 0 };
            let end = if at == hit.to.0 { to_col } else { cols };
            text.push_str(&screen.contents_between(row, first, row, end));
        }
        text
    });
    let mut top = max - old;
    if hit.from.0 < top || hit.to.0 >= top + height {
        top = hit
            .from
            .0
            .saturating_sub(height / 2)
            .max((hit.to.0 + 1).saturating_sub(height).min(hit.from.0))
            .min(max);
    }
    screen.set_scrollback(max - top);
    let start = ((hit.from.0 - top) as u16, from_col);
    let end = if hit.to.0 < top + height {
        ((hit.to.0 - top) as u16, to_col)
    } else {
        (rows - 1, cols)
    };
    Some(Selection {
        index: hit.index,
        total: count,
        anchor: hit.anchor,
        cells: (start, end),
        overflow_text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_case_insensitive_terms_select_only_the_match_and_cycle_both_ways() {
        let mut parser = vt100::Parser::new(4, 32, 8);
        parser.process("left 界e\u{301} hiT mid Hit end".as_bytes());
        let screen = parser.screen_mut();
        let mut anchor = None;
        for (reverse, nth, expected) in [
            (false, 1, "hiT"),
            (false, 2, "Hit"),
            (false, 1, "hiT"),
            (true, 2, "Hit"),
            (true, 1, "hiT"),
        ] {
            let found = select(screen, "hit", reverse, anchor).unwrap();
            anchor = Some(found.anchor);
            assert_eq!((found.index, found.total), (nth, 2));
            let ((a, b), (c, d)) = found.cells;
            assert_eq!(screen.contents_between(a, b, c, d), expected);
        }
    }

    #[test]
    fn matches_cross_soft_wraps_and_scrollback_pages_but_stop_at_hard_breaks() {
        let mut parser = vt100::Parser::new(3, 5, 30);
        parser.process(b"zz\r\nab\r\n123456789ABCDEFGHIJKLMNO\r\nlast\r\nzz\r\nlast");
        let screen = parser.screen_mut();
        let found = select(screen, "89abcdef", false, None).unwrap();
        let ((a, b), (c, d)) = found.cells;
        assert_eq!(screen.contents_between(a, b, c, d), "89ABCDEF");
        assert!(screen.scrollback() > 0);
        let long = select(screen, "456789abcdefghijklmn", true, None).unwrap();
        assert_eq!(long.overflow_text.as_deref(), Some("456789ABCDEFGHIJKLMN"));
        let old = screen.scrollback();
        assert!(select(screen, "ab123", false, None).is_none());
        assert_eq!(screen.scrollback(), old);
    }

    #[test]
    fn double_width_character_at_the_right_margin_wraps_only_without_a_hard_break() {
        for (break_bytes, expected) in [("", true), ("\r\n", false)] {
            let mut parser = vt100::Parser::new(3, 8, 5);
            parser.process(format!("1234567{break_bytes}界E").as_bytes());
            let screen = parser.screen_mut();
            assert_eq!(screen.row_wrapped(0), expected);
            let found = select(screen, "7界e", false, None);
            assert_eq!(found.is_some(), expected);
            if let Some(found) = found {
                let ((a, b), (c, d)) = found.cells;
                assert_eq!(screen.contents_between(a, b, c, d), "7界E");
            }
        }
    }

    #[test]
    fn wide_and_combining_matches_preserve_the_original_cells() {
        let mut parser = vt100::Parser::new(3, 8, 5);
        parser.process("12345678界E\u{301} tail".as_bytes());
        let screen = parser.screen_mut();
        let result = select(screen, "8界e\u{301}", false, None).unwrap();
        let ((a, b), (c, d)) = result.cells;
        assert_eq!(screen.contents_between(a, b, c, d), "8界E\u{301}");
    }
}
