//! Drawing the launcher, in the style of canoe's menus: a box with a
//! titlebar, a field showing what was typed, and a list of the matching
//! applications with their icons, the selected one highlighted.

use std::collections::HashMap;

use resvg::tiny_skia;

use super::model::Model;
use crate::canoe::scale::Scale;
use crate::canoe::{ColorGlyphs, Renderer, SoftShadowRect};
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
/// The flat drop shadow drawn without soft shadows.
const FLAT_SHADOW: i32 = 4;

const BORDER_COLOR: u32 = 0x000000FF;
/// The field is a Windows 3.1 edit control, whatever the theme: black text
/// on white in a thin black frame, its hint in the gray of disabled text.
const FIELD_BG: u32 = 0xFFFFFFFF;
const FIELD_TEXT: u32 = 0x000000FF;
const FIELD_HINT: u32 = 0x808080FF;
/// Space between the field's frame and its text.
const FIELD_INSET: i32 = 3;
const FLAT_SHADOW_COLOR: u32 = 0x404040FF;

/// The colors and font, all but the font as RGBA.
#[derive(Debug, Clone)]
pub struct Theme {
    pub font_name: Option<String>,
    pub font_size: f32,
    pub bg: u32,
    pub text: u32,
    pub highlight_bg: u32,
    pub highlight_text: u32,
    pub titlebar_bg: u32,
    pub titlebar_text: u32,
    pub shadows_enabled: bool,
    pub shadow_size: i32,
    pub shadow_color: u32,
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
            // It has the keyboard, like the active window.
            titlebar_bg: ui.titlebar_bg_active,
            titlebar_text: ui.titlebar_text_active,
            shadows_enabled: ui.shadows_enabled,
            shadow_size: ui.shadows_active_size.max(0),
            shadow_color: ui.shadows_color,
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

/// Where the launcher's parts are on its surface, in logical pixels. The
/// surface is larger than the box by the shadow around it.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub width: i32,
    pub height: i32,
    /// The box, border included.
    frame: Rect,
    row_height: i32,
    /// The titlebar along the top.
    title: Rect,
    /// The field showing the query, border included.
    field: Rect,
    /// The rows of applications.
    list: Rect,
}

impl Layout {
    pub fn new(theme: &Theme) -> Self {
        let (left, top, right, bottom) = if theme.shadows_enabled {
            let size = theme.shadow_size;
            // As canoe's menus: lit from above.
            (size, size / 2, size, size + size / 2)
        } else {
            (0, 0, FLAT_SHADOW, FLAT_SHADOW)
        };
        let row_height = theme.font_size.ceil() as i32 + PADDING_Y * 2;
        let inner_x = left + 1;
        let inner_width = WIDTH - 2;
        let title = Rect {
            x: inner_x,
            y: top + 1,
            width: inner_width,
            height: row_height,
        };
        let field = Rect {
            x: inner_x + FIELD_MARGIN,
            y: title.y + title.height + FIELD_MARGIN,
            width: inner_width - FIELD_MARGIN * 2,
            height: row_height + 2,
        };
        // Below the field and a line across the box.
        let list = Rect {
            x: inner_x,
            y: field.y + field.height + FIELD_MARGIN + 1,
            width: inner_width,
            height: row_height * ROWS as i32,
        };
        let frame = Rect {
            x: left,
            y: top,
            width: WIDTH,
            height: list.y + list.height + 1 - top,
        };
        Layout {
            width: left + WIDTH + right,
            height: frame.y + frame.height + bottom,
            frame,
            row_height,
            title,
            field,
            list,
        }
    }

    /// The row at the surface position `(x, y)`, counting from the top.
    pub fn row_at(&self, x: f64, y: f64) -> Option<usize> {
        if !self.list.contains(x, y) {
            return None;
        }
        Some(((y - self.list.y as f64) / self.row_height as f64) as usize)
    }

    fn row(&self, index: usize) -> Rect {
        Rect {
            y: self.list.y + index as i32 * self.row_height,
            height: self.row_height,
            ..self.list
        }
    }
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

/// What the titlebar says.
const TITLE: &str = "Run";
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
    renderer.clear();

    painter.shadow(&mut renderer, layout.frame);
    painter.fill(&mut renderer, layout.frame, theme.bg);
    painter.outline(&mut renderer, layout.frame, BORDER_COLOR);

    painter.fill(&mut renderer, layout.title, theme.titlebar_bg);
    painter.text(
        &mut renderer,
        TITLE,
        layout.title,
        PADDING_X,
        theme.titlebar_text,
        ColorGlyphs::Natural,
    );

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
    let separator = Rect {
        y: layout.list.y - 1,
        height: 1,
        ..layout.frame
    };
    painter.fill(&mut renderer, separator, BORDER_COLOR);

    if model.match_count() == 0 {
        let faint = theme.faint_text();
        painter.text(
            &mut renderer,
            NO_MATCHES,
            layout.row(0),
            PADDING_X,
            faint,
            ColorGlyphs::Tinted,
        );
        return;
    }
    let icon_size = scale.px(ICON_SIZE);
    let mut after_app = false;
    for (row, (index, app, selected)) in model.visible().enumerate() {
        let rect = layout.row(row);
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
        // A line between the applications and the session actions, as
        // between a menu's groups.
        let action = model.is_action(index);
        if action && after_app {
            let line = Rect { height: 1, ..rect };
            painter.fill(&mut renderer, line, theme.text);
        }
        after_app = !action;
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

    fn shadow(&self, renderer: &mut Renderer, frame: Rect) {
        let theme = self.theme;
        if !theme.shadows_enabled {
            let size = FLAT_SHADOW;
            let below = Rect {
                x: frame.x + size,
                y: frame.y + frame.height,
                width: frame.width,
                height: size,
            };
            let right = Rect {
                x: frame.x + frame.width,
                y: frame.y + size,
                width: size,
                height: frame.height,
            };
            self.fill(renderer, below, FLAT_SHADOW_COLOR);
            self.fill(renderer, right, FLAT_SHADOW_COLOR);
            return;
        }
        if theme.shadow_size <= 0 {
            return;
        }
        let (x, y, width, height) = self.device(frame);
        let drop = self.scale.px(theme.shadow_size / 2);
        crate::canoe::draw_shadow_soft(
            renderer,
            SoftShadowRect {
                x,
                y: y + drop,
                width,
                height: (height - drop).max(1),
            },
            self.scale.px(theme.shadow_size),
            0,
            theme.shadow_color,
        );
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

    fn theme(shadows: bool) -> Theme {
        Theme {
            font_name: None,
            font_size: 10.0,
            bg: 0xFFFFFFFF,
            text: 0x000000FF,
            highlight_bg: 0x000080FF,
            highlight_text: 0xFFFFFFFF,
            titlebar_bg: 0x000080FF,
            titlebar_text: 0xFFFFFFFF,
            shadows_enabled: shadows,
            shadow_size: 12,
            shadow_color: 0x00000080,
        }
    }

    #[test]
    fn the_box_is_inset_by_its_shadow() {
        let layout = Layout::new(&theme(true));
        assert_eq!(layout.frame.x, 12);
        assert_eq!(layout.frame.y, 6);
        assert_eq!(layout.width, 12 + WIDTH + 12);
        assert_eq!(layout.height, layout.frame.y + layout.frame.height + 18);

        let flat = Layout::new(&theme(false));
        assert_eq!((flat.frame.x, flat.frame.y), (0, 0));
        assert_eq!(flat.width, WIDTH + FLAT_SHADOW);
    }

    #[test]
    fn rows_are_found_under_the_pointer() {
        let layout = Layout::new(&theme(false));
        let row_height = 20;
        assert_eq!(layout.row_height, row_height);
        let first = layout.list.y as f64;
        let x = layout.list.x as f64 + 5.0;
        assert_eq!(layout.row_at(x, first), Some(0));
        assert_eq!(layout.row_at(x, first + row_height as f64 * 2.5), Some(2));
        assert_eq!(layout.row_at(x, first - 1.0), None);
        let below = (layout.list.y + layout.list.height) as f64;
        assert_eq!(layout.row_at(x, below), None);
        assert_eq!(layout.row_at(0.0, first), None);
    }

    #[test]
    fn colors_turn_from_rgba_to_argb() {
        assert_eq!(argb(0x11223344), 0x44112233);
    }

    #[test]
    fn hints_are_halfway_between_text_and_background() {
        assert_eq!(theme(false).faint_text(), 0x7F7F7FFF);
    }
}
