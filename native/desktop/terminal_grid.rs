use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke, Ui, Vec2};
use vt100::{Color, Screen};

pub const BG: Color32 = Color32::from_rgb(25, 27, 30);
const FG: Color32 = Color32::from_rgb(223, 224, 226);
pub type CellPos = (u16, u16);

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
}
fn palette(c: Color, default: Color32, bold: bool) -> Color32 {
    const ANSI: [[u8; 3]; 16] = [
        [30, 31, 34],
        [205, 76, 76],
        [83, 171, 116],
        [209, 161, 71],
        [88, 143, 210],
        [164, 121, 187],
        [74, 164, 168],
        [205, 206, 209],
        [112, 115, 122],
        [243, 113, 107],
        [120, 203, 146],
        [238, 203, 101],
        [130, 179, 241],
        [201, 161, 223],
        [116, 209, 212],
        [246, 247, 249],
    ];
    let rgb = match c {
        Color::Default => return default,
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Idx(n @ 0..=15) => ANSI[(if bold && n < 8 { n + 8 } else { n }) as usize],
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
    ) {
        let painter = ui.painter_at(area);
        let origin = area.min + egui::vec2(5., 4.);
        let text_offset = (cell.y - ui.fonts_mut(|fonts| fonts.row_height(font))).max(0.) * 0.5;
        for (y, row) in self.lines.iter().enumerate() {
            let top = origin.y + cell.y * y as f32;
            for run in row {
                let style = run.style;
                let mut fg = palette(style.fg, FG, style.bold);
                let mut bg = palette(style.bg, BG, false);
                if style.inverse {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if style.dim {
                    fg = fg.gamma_multiply(0.65);
                }
                let pos = Pos2::new(origin.x + cell.x * f32::from(run.column), top);
                let rect = Rect::from_min_size(
                    pos,
                    egui::vec2(cell.x * f32::from(run.end - run.column), cell.y),
                );
                if bg != BG {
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
                    painter.text(text_pos, egui::Align2::LEFT_TOP, &run.text, font.clone(), fg);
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
                            Color32::from_rgba_unmultiplied(120, 168, 232, 76),
                        );
                    }
                }
            }
        }
        if focused && let Some((r, c)) = self.cursor {
            let pos = origin + egui::vec2(cell.x * f32::from(c), cell.y * f32::from(r));
            painter.rect_stroke(
                Rect::from_min_size(pos, cell),
                0,
                Stroke::new(1.0_f32, FG),
                egui::StrokeKind::Inside,
            );
        }
    }
}
