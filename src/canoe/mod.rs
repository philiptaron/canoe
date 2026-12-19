//! Canoe - River Window Manager core modules

mod app_info;
mod context;
mod desktop;
mod edge_resistance;
mod font;
mod geometry;
mod menu;
mod output;
mod render;
pub mod scale;
mod seat;
mod shade;
mod shadow;
pub mod share_picker;
mod shield;
pub mod surface;
pub mod titlebar;
mod tooltip;
pub mod window;

pub use app_info::{app_name, locale_variants, xdg_data_dirs};
pub use context::Context;
pub use desktop::{
    desktop_input_area, load_named_icon, regular_weight_font_query, ClientIcon, DesktopSurface,
    IconRect, IconTheme, CLIENT_ICON_MAX_EDGE, ICON_SIZE,
};
pub use font::{clusters as text_clusters, measure_text};
pub use geometry::{Rect, Span};
pub use menu::{IconMenuEntry, MenuItem, MenuMark, MenuTheme, WindowMenu};
pub use output::{Output, OutputId};
pub use render::{ColorGlyphs, Renderer};
pub use seat::{Click, PointerTarget, Seat, SeatId};
pub use shade::{luminance, Shade};
pub use shadow::WindowShadow;
pub use shield::ShieldSurface;
pub use titlebar::Titlebar;
pub use tooltip::IconTooltip;
pub use window::{Window, WindowEvent, WindowId};

/// Window menu interaction modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowMenuMode {
    Pointer,
    AltTab,
}
