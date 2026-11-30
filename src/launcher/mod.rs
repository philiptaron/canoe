//! Canoe's application launcher, `canoe launcher`.
//!
//! It runs in a process of its own, as a client of the compositor like any
//! other launcher, so that reading desktop entries and icons, which any
//! program the user installs can provide, happens outside the compositor.

pub mod apps;
pub mod client;
pub mod launch;
pub mod matcher;
pub mod model;
pub mod view;

/// The command that runs the launcher: `canoe launcher`.
pub const COMMAND: &str = "launcher";

/// `canoe launcher`: show the launcher, and run the application picked in
/// place of this process. Returns the exit status if none is run.
pub fn run() -> i32 {
    let config = crate::config::load_config(false);
    let theme = view::Theme::from_ui(&config.ui);
    let model = model::Model::new(apps::installed(), view::ROWS);
    match client::show(model, theme) {
        Ok(Some(picked)) => {
            launch::exec(&picked.app, &config.terminal_cmd, picked.token.as_deref())
        }
        Ok(None) => 0,
        Err(e) => {
            eprintln!("canoe: launcher: {e}");
            1
        }
    }
}
