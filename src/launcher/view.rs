//! Drawing what the launcher's window holds: a field showing what was
//! typed, and below a line, the matching applications with their icons,
//! the selected one highlighted in the colors of canoe's menus. Canoe
//! draws the window's titlebar and border around it, as for any window.

use std::collections::HashMap;

use resvg::tiny_skia;

use super::model::Model;
use crate::canoe::scale::Scale;
use crate::canoe::{ColorGlyphs, Renderer};
use crate::config::UiConfig;

/// How many rows of applications show at once.
pub const ROWS: usize = 10;

// Layout metrics, in logical pixels.
const WIDTH: i32 = 440;
const PADDING_X: i32 = 11;
const PADDING_Y: i32 = 5;
const ICON_SIZE: i32 = 16;
const ICON_GAP: i32 = 8;
/// Space around the field.
const FIELD_MARGIN: i32 = 8;
/// The height of the row between the applications and the session
/// actions, with a line across its middle, as between a menu's groups.
const SEPARATOR_HEIGHT: i32 = 9;

const BORDER_COLOR: u32 = 0x000000FF;
/// The field is a Windows 3.1 edit control, whatever the theme: black text
/// on white in a thin black frame, its hint in the gray of disabled text.
const FIELD_BG: u32 = 0xFFFFFFFF;
const FIELD_TEXT: u32 = 0x000000FF;
const FIELD_HINT: u32 = 0x808080FF;
/// Space between the field's frame and its text.
const FIELD_INSET: i32 = 3;

/// The colors and font, all but the font as RGBA.
#[derive(Debug, Clone)]
pub struct Theme {
    pub font_name: Option<String>,
    pub font_size: f32,
    pub bg: u32,
    pub text: u32,
    pub highlight_bg: u32,
    pub highlight_text: u32,
}

impl Theme {
    pub fn from_ui(ui: &UiConfig) -> Self {
        Theme {
            font_name: ui.font_name.clone(),
            font_size: ui.font_size,
            bg: ui.menu_bg,
            text: ui.menu_text,
            highlight_bg: ui.menu_highlight_bg,
            highlight_text: ui.menu_highlight_text,
        }
    }

    /// The text color halfway to the background, for hints.
    fn faint_text(&self) -> u32 {
        let mix = |shift: u32| {
            let a = (self.text >> shift) & 0xff;
            let b = (self.bg >> shift) & 0xff;
            ((a + b) / 2) << shift
        };
        mix(24) | mix(16) | mix(8) | (self.text & 0xff)
    }
}

/// A rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x as f64
            && y >= self.y as f64
            && x < (self.x + self.width) as f64
            && y < (self.y + self.height) as f64
    }
}

/// Where the launcher's parts are in its window, in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The window's size, which doesn't change.
    pub width: i32,
    pub height: i32,
    row_height: i32,
    /// The field showing the query, border included.
    field: Rect,
    /// The rows of applications, and room for the line before the session
    /// actions.
    list: Rect,
}

impl Layout {
    pub fn new(theme: &Theme) -> Self {
        let row_height = theme.font_size.ceil() as i32 + PADDING_Y * 2;
        let field = Rect {
            x: FIELD_MARGIN,
            y: FIELD_MARGIN,
            width: WIDTH - FIELD_MARGIN * 2,
            height: row_height + 2,
        };
        // Below the field and a line across the window.
        let list = Rect {
            x: 0,
            y: field.y + field.height + FIELD_MARGIN + 1,
            width: WIDTH,
            height: row_height * ROWS as i32 + SEPARATOR_HEIGHT,
        };
        Layout {
            width: WIDTH,
            height: list.y + list.height,
            row_height,
            field,
            list,
        }
    }

    /// The row at the window position `(x, y)`, counting from the top, with
    /// the line before the session actions above row `separator`.
    pub fn row_at(&self, x: f64, y: f64, separator: Option<usize>) -> Option<usize> {
        (0..ROWS).find(|&index| self.row(index, separator).contains(x, y))
    }

    fn row(&self, index: usize, separator: Option<usize>) -> Rect {
        let below_separator = separator.is_some_and(|row| index >= row);
        Rect {
            y: self.list.y
                + index as i32 * self.row_height
                + i32::from(below_separator) * SEPARATOR_HEIGHT,
            height: self.row_height,
            ..self.list
        }
    }

    /// The line between the applications and the session actions, above
    /// row `separator`.
    fn separator(&self, separator: usize) -> Rect {
        Rect {
            y: self.list.y + separator as i32 * self.row_height,
            height: SEPARATOR_HEIGHT,
            ..self.list
        }
    }
}

/// The row the first session action shows in, if an application shows
/// above it: the line between them goes above that row.
pub fn separator_row(model: &Model) -> Option<usize> {
    let mut after_app = false;
    for (row, (index, _, _)) in model.visible().enumerate() {
        let action = model.is_action(index);
        if action && after_app {
            return Some(row);
        }
        after_app = !action;
    }
    None
}

/// Application icons drawn at one size, by their index among the
/// applications, loaded as their rows first show.
#[derive(Default)]
pub struct Icons {
    size: i32,
    loaded: HashMap<usize, Option<tiny_skia::Pixmap>>,
}

impl Icons {
    fn get(&mut self, index: usize, name: Option<&str>, size: i32) -> Option<&tiny_skia::Pixmap> {
        if size != self.size {
            self.loaded.clear();
            self.size = size;
        }
        self.loaded
            .entry(index)
            .or_insert_with(|| crate::canoe::load_named_icon(name?, size))
            .as_ref()
    }
}

/// What the empty field says.
const HINT: &str = "Type to find an application";
/// What the list says when nothing matches.
const NO_MATCHES: &str = "No matching applications";

/// Draw the launcher into `pixels`, a buffer of `layout`'s size at `scale`.
pub fn draw(
    pixels: &mut [u8],
    scale: Scale,
    layout: &Layout,
    theme: &Theme,
    model: &Model,
    icons: &mut Icons,
) {
    let width = scale.px(layout.width);
    let height = scale.px(layout.height);
    let Some(mut renderer) = Renderer::new(pixels, width, height) else {
        return;
    };
    let painter = Painter {
        scale,
        theme,
        line: scale.px(1).max(1),
    };
    let window = Rect {
        x: 0,
        y: 0,
        width: layout.width,
        height: layout.height,
    };
    painter.fill(&mut renderer, window, theme.bg);

    // The field, and the line between it and the list.
    painter.fill(&mut renderer, layout.field, FIELD_BG);
    painter.outline(&mut renderer, layout.field, BORDER_COLOR);
    let text_area = Rect {
        x: layout.field.x + 1,
        y: layout.field.y + 1,
        width: layout.field.width - 2,
        height: layout.field.height - 2,
    };
    let (text, color) = match model.query() {
        "" => (HINT, FIELD_HINT),
        query => (query, FIELD_TEXT),
    };
    painter.text(
        &mut renderer,
        text,
        text_area,
        FIELD_INSET,
        color,
        ColorGlyphs::Natural,
    );
    painter.cursor(&mut renderer, text_area, &model.query()[..model.cursor()]);
    let line = Rect {
        y: layout.list.y - 1,
        height: 1,
        ..window
    };
    painter.fill(&mut renderer, line, BORDER_COLOR);

    if model.match_count() == 0 {
        let faint = theme.faint_text();
        painter.text(
            &mut renderer,
            NO_MATCHES,
            layout.row(0, None),
            PADDING_X,
            faint,
            ColorGlyphs::Tinted,
        );
        return;
    }
    let icon_size = scale.px(ICON_SIZE);
    let separator = separator_row(model);
    if let Some(row) = separator {
        // As canoe's menus draw it: inset, in the text's color halfway to
        // the background.
        let rect = layout.separator(row);
        let inset = PADDING_X / 2;
        let line = Rect {
            x: rect.x + inset,
            y: rect.y + rect.height / 2,
            width: rect.width - inset * 2,
            height: 1,
        };
        painter.fill(&mut renderer, line, theme.faint_text());
    }
    for (row, (index, app, selected)) in model.visible().enumerate() {
        let rect = layout.row(row, separator);
        let (bg, text, glyphs) = if selected {
            (
                theme.highlight_bg,
                theme.highlight_text,
                ColorGlyphs::Natural,
            )
        } else {
            (theme.bg, theme.text, ColorGlyphs::Tinted)
        };
        painter.fill(&mut renderer, rect, bg);
        if let Some(icon) = icons.get(index, app.icon.as_deref(), icon_size) {
            let x = scale.px(rect.x + PADDING_X);
            let y = scale.px(rect.y) + (scale.px(rect.height) - icon_size) / 2;
            renderer.blit_pixmap(icon, x, y);
        }
        painter.text(
            &mut renderer,
            &app.name,
            rect,
            PADDING_X + ICON_SIZE + ICON_GAP,
            text,
            glyphs,
        );
    }
}

/// Draws rectangles and text given in logical pixels.
struct Painter<'a> {
    scale: Scale,
    theme: &'a Theme,
    /// A thin line's thickness, in device pixels.
    line: i32,
}

impl Painter<'_> {
    /// `rect` in device pixels: `(x, y, width, height)`.
    fn device(&self, rect: Rect) -> (i32, i32, i32, i32) {
        let x = self.scale.px(rect.x);
        let y = self.scale.px(rect.y);
        (
            x,
            y,
            self.scale.px(rect.x + rect.width) - x,
            self.scale.px(rect.y + rect.height) - y,
        )
    }

    fn fill(&self, renderer: &mut Renderer, rect: Rect, rgba: u32) {
        let (x, y, width, height) = self.device(rect);
        renderer.fill_rect(x, y, width, height, argb(rgba));
    }

    /// A line around the inside of `rect`.
    fn outline(&self, renderer: &mut Renderer, rect: Rect, rgba: u32) {
        let (x, y, width, height) = self.device(rect);
        let (line, color) = (self.line, argb(rgba));
        renderer.fill_rect(x, y, width, line, color);
        renderer.fill_rect(x, y + height - line, width, line, color);
        renderer.fill_rect(x, y, line, height, color);
        renderer.fill_rect(x + width - line, y, line, height, color);
    }

    /// Draw `text` in `rect`, `indent` logical pixels in from its left.
    fn text(
        &self,
        renderer: &mut Renderer,
        text: &str,
        rect: Rect,
        indent: i32,
        rgba: u32,
        glyphs: ColorGlyphs,
    ) {
        let (x, y, width, height) = self.device(rect);
        let indent = self.scale.px(indent);
        renderer.render_text(
            text,
            x + indent,
            y,
            width - indent,
            height,
            self.scale.factor(),
            argb(rgba),
            glyphs,
            self.theme.font_size,
            self.theme.font_name.as_deref(),
            0,
        );
    }

    /// The text cursor in the field `rect`, after `before`.
    fn cursor(&self, renderer: &mut Renderer, rect: Rect, before: &str) {
        let (x, y, width, height) = self.device(rect);
        let font_px = self.scale.px_f(self.theme.font_size);
        let advance = if before.is_empty() {
            0
        } else {
            crate::canoe::measure_text(self.theme.font_name.as_deref(), font_px, before)
                .unwrap_or(0.0) as i32
        };
        let inset = self.scale.px(PADDING_Y - 1);
        let cursor_x = (x + self.scale.px(FIELD_INSET) + advance).min(x + width - self.line);
        renderer.fill_rect(
            cursor_x,
            y + inset,
            self.line,
            height - inset * 2,
            argb(FIELD_TEXT),
        );
    }
}

/// An RGBA color as the renderer takes it, ARGB.
fn argb(rgba: u32) -> u32 {
    rgba.rotate_right(8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme() -> Theme {
        Theme {
            font_name: None,
            font_size: 10.0,
            bg: 0xFFFFFFFF,
            text: 0x000000FF,
            highlight_bg: 0x000080FF,
            highlight_text: 0xFFFFFFFF,
        }
    }

    #[test]
    fn the_window_holds_the_field_and_the_rows() {
        let layout = Layout::new(&theme());
        assert_eq!(layout.width, WIDTH);
        assert_eq!(layout.field.y, FIELD_MARGIN);
        assert_eq!(
            layout.height,
            layout.list.y + 20 * ROWS as i32 + SEPARATOR_HEIGHT
        );
    }

    #[test]
    fn rows_are_found_under_the_pointer() {
        let layout = Layout::new(&theme());
        let row_height = 20;
        assert_eq!(layout.row_height, row_height);
        let first = layout.list.y as f64;
        let x = 5.0;
        assert_eq!(layout.row_at(x, first, None), Some(0));
        assert_eq!(
            layout.row_at(x, first + row_height as f64 * 2.5, None),
            Some(2)
        );
        assert_eq!(layout.row_at(x, first - 1.0, None), None);
        let below = (layout.list.y + row_height * ROWS as i32) as f64;
        assert_eq!(layout.row_at(x, below, None), None);
        assert_eq!(layout.row_at(-1.0, first, None), None);
    }

    #[test]
    fn rows_below_the_separator_move_down_past_it() {
        let layout = Layout::new(&theme());
        let first = layout.list.y as f64;
        let x = 5.0;
        // The line takes the space above row 2.
        assert_eq!(layout.row_at(x, first + 45.0, Some(2)), None);
        assert_eq!(
            layout.row_at(x, first + 40.0 + SEPARATOR_HEIGHT as f64, Some(2)),
            Some(2)
        );
        assert_eq!(layout.row_at(x, first + 25.0, Some(2)), Some(1));
        let last = (layout.list.y + layout.list.height - 1) as f64;
        assert_eq!(layout.row_at(x, last, Some(2)), Some(ROWS - 1));
    }

    #[test]
    fn colors_turn_from_rgba_to_argb() {
        assert_eq!(argb(0x11223344), 0x44112233);
    }

    #[test]
    fn hints_are_halfway_between_text_and_background() {
        assert_eq!(theme().faint_text(), 0x7F7F7FFF);
    }
}
