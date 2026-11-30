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
pub mod session;
pub mod view;

/// The command that runs the launcher: `canoe launcher`.
pub const COMMAND: &str = "launcher";

/// `canoe launcher`: show the launcher, and run the application picked in
/// place of this process. Returns the exit status if none is run.
pub fn run() -> i32 {
    let config = crate::config::load_config(false);
    let theme = view::Theme::from_ui(&config.ui);
    let connection = match wayland_client::Connection::connect_to_env() {
        Ok(connection) => connection,
        Err(e) => {
            eprintln!("canoe: launcher: {e}");
            return 1;
        }
    };
    let compositor = session::compositor_pid(&connection);
    let model = model::Model::new(
        apps::installed(),
        session::available(compositor),
        view::ROWS,
    );
    let picked = match client::show(connection, model, theme) {
        Ok(Some(picked)) => picked,
        Ok(None) => return 0,
        Err(e) => {
            eprintln!("canoe: launcher: {e}");
            return 1;
        }
    };
    match picked.choice {
        model::Choice::App(app) => {
            launch::exec(&app, &config.terminal_cmd, picked.token.as_deref())
        }
        model::Choice::Session(action) => match action.perform(compositor) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("canoe: launcher: {action:?}: {e}");
                1
            }
        },
    }
}
