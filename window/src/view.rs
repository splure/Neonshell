//! Paints the terminal grid and maps window positions to cells.

use alacritty_terminal::index::{Point, Side};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{point_to_viewport, viewport_to_point};
use alacritty_terminal::vte::ansi::CursorShape;
use eframe::egui::{Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::session::{GridSize, Terminal};
use crate::theme;

/// Where the grid sits in the window.
#[derive(Clone, Copy)]
pub struct Layout {
    origin: Pos2,
    cell: Vec2,
    text_size: f32,
    /// The grid with its padding; clicks here belong to the terminal.
    pub area: Rect,
    pub size: GridSize,
}

impl Layout {
    pub fn new(ui: &Ui, area: Rect, text_size: f32) -> Self {
        // The tab row above already leaves space.
        let min = area.min + vec2(theme::PADDING, theme::GAP);
        let inner = Rect::from_min_max(min, area.max - Vec2::splat(theme::PADDING));
        let font = theme::font(text_size, false, false);
        let scale = ui.ctx().pixels_per_point();
        let cell = ui.ctx().fonts_mut(|fonts| {
            // Whole-pixel rows keep box-drawing characters joined.
            let height = (fonts.row_height(&font) * scale).round() / scale;
            vec2(fonts.glyph_width(&font, 'M'), height)
        });
        let size = GridSize {
            cols: ((inner.width() / cell.x) as usize).clamp(2, 1000),
            rows: ((inner.height() / cell.y) as usize).clamp(1, 1000),
        };
        Self { origin: inner.min, cell, text_size, area, size }
    }

    pub fn row_height(&self) -> f32 {
        self.cell.y
    }

    fn cell_pos(&self, col: usize, row: usize) -> Pos2 {
        self.origin + vec2(col as f32 * self.cell.x, row as f32 * self.cell.y)
    }

    fn cells(&self, col: usize, row: usize, count: usize) -> Rect {
        Rect::from_min_max(self.cell_pos(col, row), self.cell_pos(col + count, row + 1))
    }

    /// The nearest cell on screen and which half of it the position is in.
    pub fn cell_at(&self, pos: Pos2) -> (Point<usize>, Side) {
        let offset = (pos - self.origin) / self.cell;
        let col = offset.x.clamp(0.0, self.size.cols as f32 - 0.01);
        let row = offset.y.clamp(0.0, self.size.rows as f32 - 0.01);
        let side = if col.fract() < 0.5 { Side::Left } else { Side::Right };
        (Point::new(row as usize, (col as usize).into()), side)
    }

    /// Like `cell_at`, but as a position in the scrollback.
    pub fn grid_point_at(&self, pos: Pos2, term: &Terminal) -> (Point, Side) {
        let (point, side) = self.cell_at(pos);
        (viewport_to_point(term.grid().display_offset(), point), side)
    }
}

/// Neighboring cells drawn together because they look alike.
struct Run {
    col: usize,
    row: usize,
    len: usize,
    text: String,
    color: Color32,
    flags: Flags,
}

const LINES: Flags = Flags::ALL_UNDERLINES.union(Flags::STRIKEOUT);
const STYLE: Flags = LINES.union(Flags::BOLD_ITALIC);

/// Returns where the cursor is, for placing input-method popups.
pub fn paint(painter: &Painter, layout: &Layout, term: &Terminal, focused: bool) -> Rect {
    let colors = theme::current();
    let content = term.renderable_content();
    let scale = painter.pixels_per_point();
    let snap = |v: f32| (v * scale).round() / scale;
    let fill = |rect: Rect, color| {
        let min = pos2(snap(rect.min.x), snap(rect.min.y));
        let max = pos2(snap(rect.max.x), snap(rect.max.y));
        painter.rect_filled(Rect::from_min_max(min, max), 0.0, color);
    };

    let cursor = point_to_viewport(content.display_offset, content.cursor.point)
        .filter(|p| p.line < layout.size.rows && p.column.0 < layout.size.cols);
    let cursor_shape = match (content.cursor.shape, focused) {
        (CursorShape::Block, false) => CursorShape::HollowBlock,
        (shape, _) => shape,
    };

    let mut backgrounds: Vec<(usize, usize, usize, Color32)> = Vec::new();
    let mut runs: Vec<Run> = Vec::new();
    for item in content.display_iter {
        let Some(point) = point_to_viewport(content.display_offset, item.point) else { continue };
        let (row, col) = (point.line, point.column.0);
        let cell: &Cell = item.cell;
        if row >= layout.size.rows || cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };

        let mut fg = theme::resolve(cell.fg, content.colors);
        let mut bg = theme::resolve(cell.bg, content.colors);
        if cell.flags.contains(Flags::DIM) {
            fg = theme::dim(fg);
        }
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if content.selection.is_some_and(|s| s.contains(item.point)) {
            bg = colors.selection;
        }
        if cursor_shape == CursorShape::Block && cursor == Some(point) {
            fg = colors.background;
        }

        if bg != colors.background {
            match backgrounds.last_mut() {
                Some((c, r, len, color)) if *r == row && *c + *len == col && *color == bg => {
                    *len += width;
                }
                _ => backgrounds.push((col, row, width, bg)),
            }
        }

        let flags = cell.flags & STYLE;
        let hidden = cell.flags.contains(Flags::HIDDEN) || cell.c.is_control();
        let c = if hidden { ' ' } else { cell.c };
        if c == ' ' && !flags.intersects(LINES) {
            continue;
        }
        // Only ASCII is sure to match the cell width; anything else gets placed on its own.
        let joins = c.is_ascii()
            && runs.last().is_some_and(|run| {
                run.row == row
                    && run.col + run.len == col
                    && run.color == fg
                    && run.flags == flags
                    && run.text.is_ascii()
            });
        if !joins {
            runs.push(Run { col, row, len: 0, text: String::new(), color: fg, flags });
        }
        if let Some(run) = runs.last_mut() {
            run.len += width;
            run.text.push(c);
            run.text.extend(cell.zerowidth().into_iter().flatten());
        }
    }

    for (col, row, len, color) in backgrounds {
        fill(layout.cells(col, row, len), color);
    }

    let cursor_rect = cursor.map_or(Rect::from_min_size(layout.origin, Vec2::ZERO), |p| {
        layout.cells(p.column.0, p.line, 1)
    });
    if cursor.is_some() {
        let color = if focused { colors.accent } else { theme::dim(colors.accent) };
        let width = theme::CURSOR_WIDTH;
        match cursor_shape {
            CursorShape::Block => fill(cursor_rect, color),
            CursorShape::Beam => fill(cursor_rect.with_max_x(cursor_rect.min.x + width), color),
            CursorShape::Underline => {
                fill(cursor_rect.with_min_y(cursor_rect.max.y - width), color);
            }
            CursorShape::HollowBlock => {
                painter.rect_stroke(cursor_rect, 0.0, Stroke::new(1.0, color), StrokeKind::Inside);
            }
            CursorShape::Hidden => {}
        }
    }

    for run in runs {
        let rect = layout.cells(run.col, run.row, run.len);
        let font = theme::font(
            layout.text_size,
            run.flags.contains(Flags::BOLD),
            run.flags.contains(Flags::ITALIC),
        );
        let galley = painter.layout_no_wrap(run.text, font, run.color);
        painter.galley(rect.min, galley, run.color);
        let line = |y: f32| fill(Rect::from_x_y_ranges(rect.x_range(), y..=y + 1.0), run.color);
        if run.flags.intersects(Flags::ALL_UNDERLINES) {
            line(rect.max.y - 2.0);
        }
        if run.flags.contains(Flags::STRIKEOUT) {
            line(rect.center().y);
        }
    }
    cursor_rect
}
