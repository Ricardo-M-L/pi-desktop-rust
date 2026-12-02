use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke, Ui, Vec2};
use vt100::{Color, Screen};

// Same mode-dependent ANSI colours as the reference xterm. Extended indexed
// colours and application-supplied RGB values have a fixed meaning in both modes.
const LIGHT_ANSI: [u32; 16] = [
    0x1f2328, 0xcf222e, 0x116329, 0x9a6700, 0x0969da, 0x8250df, 0x1b7c83, 0x6e7781, 0x57606a,
    0xa40e26, 0x1a7f37, 0x7d4e00, 0x218bff, 0xa475f9, 0x3192aa, 0x8c959f,
];
const DARK_ANSI: [u32; 16] = [
    0x484f58, 0xff7b72, 0x3fb950, 0xd29922, 0x58a6ff, 0xbc8cff, 0x39c5cf, 0xb1bac4, 0x6e7681,
    0xffa198, 0x56d364, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xf0f6fc,
];
pub type CellPos = (u16, u16);

// The xterm host has 10 points of left padding, 4 points on each vertical
// edge, and 4 points of right padding before its 14-point scroll bar.
const GRID_LEFT: f32 = 10.;
const GRID_RIGHT: f32 = 4. + 14.;
const GRID_VERTICAL: f32 = 4.;

pub(crate) fn grid_origin(rect: Rect) -> Pos2 {
    rect.min + egui::vec2(GRID_LEFT, GRID_VERTICAL)
}

#[derive(Default)]
pub(crate) enum FontFit {
    #[default]
    New,
    FirstGrid {
        rows: u16,
        cols: u16,
        scale: f32,
    },
    Loaded,
}

impl FontFit {
    fn cell_height(&self, points: f32, scale: f32) -> f32 {
        // Chromium initially measures the fallback font. xterm remeasures the
        // loaded webfont on the next grid resize. Geist Mono's hhea ascent
        // and descent are 1005 and 295 per 1000 units respectively.
        let height = match self {
            Self::Loaded => (points * 1.005).round() + (points * 0.295).round(),
            _ => points * 6.0 / 5.0,
        };
        ((height * scale).ceil() * 1.25).floor() / scale
    }

    pub(crate) fn fit(
        &mut self,
        pane: egui::Vec2,
        advance: f32,
        points: f32,
        scale: f32,
        window_font_used: &mut bool,
    ) -> (egui::Vec2, CellPos) {
        // All xterm instances in one renderer share the loaded font. Only the
        // first pane in a fresh window starts with the fallback measurements.
        if matches!(self, Self::New) && std::mem::replace(window_font_used, true) {
            *self = Self::Loaded;
        }
        let available_height = (pane.y - GRID_VERTICAL * 2.).floor();
        let cols = (((pane.x - GRID_LEFT - GRID_RIGHT).floor() / advance) as u16).clamp(5, 500);
        let mut height = self.cell_height(points, scale);
        let rows = ((available_height / height) as u16).clamp(2, 300);
        match *self {
            Self::New => *self = Self::FirstGrid { rows, cols, scale },
            Self::FirstGrid {
                rows: initial_rows,
                cols: initial_cols,
                scale: initial_scale,
            } if (rows, cols, scale) != (initial_rows, initial_cols, initial_scale) => {
                *self = Self::Loaded;
                height = self.cell_height(points, scale);
            }
            _ => {}
        }
        (
            egui::vec2(advance, height),
            (((available_height / height) as u16).clamp(2, 300), cols),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Style {
    fg: Color,
    bg: Color,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
}
struct Run {
    column: u16,
    end: u16,
    style: Style,
    text: String,
}
#[derive(Default)]
pub struct Grid {
    lines: Vec<Vec<Run>>,
    pub cursor: Option<CellPos>,
    pub size: CellPos,
    pub app_cursor: bool,
    pub bracketed: bool,
    pub pointer_modes: super::terminal_ui::PointerModes,
    pub scrollback: usize,
    pub history_rows: usize,
}
fn palette(c: Color, default: Color32, bold: bool, dark: bool) -> Color32 {
    let rgb = match c {
        Color::Default => return default,
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Idx(n @ 0..=15) => {
            let ansi = if dark { &DARK_ANSI } else { &LIGHT_ANSI };
            let index = if bold && n < 8 { n + 8 } else { n };
            return crate::theme::from_hex(ansi[usize::from(index)]);
        }
        Color::Idx(n @ 16..=231) => {
            let n = n - 16;
            let level = [0, 95, 135, 175, 215, 255];
            [
                level[(n / 36) as usize],
                level[(n / 6 % 6) as usize],
                level[(n % 6) as usize],
            ]
        }
        Color::Idx(n) => [8 + (n - 232) * 10; 3],
    };
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}
impl Grid {
    #[cfg(feature = "qa-input")]
    pub fn contains_text(&self, text: &str) -> bool {
        self.lines
            .iter()
            .flatten()
            .any(|run| run.text.contains(text))
    }
    pub fn read(&mut self, s: &Screen) {
        self.lines.clear();
        self.size = s.size();
        self.cursor = (!s.hide_cursor() && s.scrollback() == 0).then(|| s.cursor_position());
        self.app_cursor = s.application_cursor();
        self.bracketed = s.bracketed_paste();
        self.pointer_modes = super::terminal_ui::PointerModes::from(s);
        self.scrollback = s.scrollback();
        self.history_rows = s.history_rows();
        for row in 0..self.size.0 {
            let mut runs: Vec<Run> = vec![];
            for col in 0..self.size.1 {
                let Some(cell) = s.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let style = Style {
                    fg: cell.fgcolor(),
                    bg: cell.bgcolor(),
                    bold: cell.bold(),
                    dim: cell.dim(),
                    italic: cell.italic(),
                    underline: cell.underline(),
                    inverse: cell.inverse(),
                };
                if !cell.has_contents() && style == Style::default() {
                    continue;
                }
                let end = (col + 1 + u16::from(cell.is_wide())).min(self.size.1);
                if !runs
                    .last()
                    .is_some_and(|r| r.style == style && r.end == col)
                {
                    runs.push(Run {
                        column: col,
                        end: col,
                        style,
                        text: String::new(),
                    });
                }
                let run = runs.last_mut().unwrap();
                run.end = end;
                run.text.push_str(if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                });
            }
            self.lines.push(runs);
        }
    }
    pub fn paint(
        &self,
        ui: &Ui,
        area: Rect,
        cell: Vec2,
        font: &FontId,
        selection: Option<(CellPos, CellPos)>,
        focused: bool,
        cursor_visible: bool,
    ) {
        let dark = ui.visuals().dark_mode;
        let ink = ui.visuals().text_color();
        let surface = ui.visuals().window_fill;
        let painter = ui.painter_at(area);
        let origin = grid_origin(area);
        let text_offset = (cell.y - ui.fonts_mut(|fonts| fonts.row_height(font))).max(0.) * 0.5;
        for (y, row) in self.lines.iter().enumerate() {
            let top = origin.y + cell.y * y as f32;
            for run in row {
                let style = run.style;
                let mut fg = palette(style.fg, ink, style.bold, dark);
                let mut bg = palette(style.bg, surface, false, dark);
                if style.inverse {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if style.dim {
                    fg = fg.gamma_multiply(0.5);
                }
                let pos = Pos2::new(origin.x + cell.x * f32::from(run.column), top);
                let rect = Rect::from_min_size(
                    pos,
                    egui::vec2(cell.x * f32::from(run.end - run.column), cell.y),
                );
                if bg != surface {
                    painter.rect_filled(rect, 0, bg);
                }
                let text_pos = pos + egui::vec2(0., text_offset);
                if style.italic || style.underline {
                    let fmt = egui::TextFormat {
                        font_id: font.clone(),
                        color: fg,
                        italics: style.italic,
                        underline: if style.underline {
                            Stroke::new(1.0_f32, fg)
                        } else {
                            Stroke::NONE
                        },
                        ..Default::default()
                    };
                    let mut job = egui::text::LayoutJob::default();
                    job.append(&run.text, 0., fmt);
                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                    painter.galley(text_pos, galley, fg);
                } else {
                    painter.text(
                        text_pos,
                        egui::Align2::LEFT_TOP,
                        &run.text,
                        font.clone(),
                        fg,
                    );
                }
            }
            if let Some((start, end)) = selection {
                let r = y as u16;
                if r >= start.0 && r <= end.0 {
                    let first = if r == start.0 { start.1 } else { 0 };
                    let last = if r == end.0 { end.1 } else { self.size.1 };
                    if last > first {
                        painter.rect_filled(
                            Rect::from_min_size(
                                Pos2::new(origin.x + cell.x * f32::from(first), top),
                                egui::vec2(cell.x * f32::from(last - first), cell.y),
                            ),
                            0,
                            match (focused, dark) {
                                (true, true) => Color32::from_rgba_unmultiplied(77, 170, 252, 82),
                                (true, false) => Color32::from_rgba_unmultiplied(22, 93, 255, 46),
                                (false, true) => Color32::from_white_alpha(31),
                                (false, false) => Color32::from_black_alpha(20),
                            },
                        );
                    }
                }
            }
        }
        if cursor_visible && let Some((r, c)) = self.cursor {
            let pos = origin + egui::vec2(cell.x * f32::from(c), cell.y * f32::from(r));
            if focused {
                painter.rect_filled(Rect::from_min_size(pos, egui::vec2(2., cell.y)), 0, ink);
            } else {
                painter.rect_stroke(
                    Rect::from_min_size(pos, cell),
                    0,
                    Stroke::new(1_f32, ink),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn resize_and_reopen_follow_the_reference_terminal_font_measurement() {
        let mut fit = FontFit::New;
        let initial = egui::vec2(972., 247.);
        let resized = egui::vec2(931., 351.);
        let mut font_used = false;
        let mut measure = |fit: &mut FontFit, area| fit.fit(area, 7.5, 12.5, 2., &mut font_used);
        assert_eq!(
            measure(&mut fit, initial),
            (egui::vec2(7.5, 18.5), (12, 125))
        );
        assert_eq!(measure(&mut fit, initial).1, (12, 125));
        assert_eq!(
            measure(&mut fit, resized),
            (egui::vec2(7.5, 21.), (16, 120))
        );
        assert_eq!(measure(&mut FontFit::New, resized), (egui::vec2(7.5, 21.), (16, 120)));
        assert_eq!(
            FontFit::New.fit(resized, 7.5, 12.5, 2., &mut false),
            (egui::vec2(7.5, 18.5), (18, 120))
        );
    }
}
