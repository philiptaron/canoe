//! Running the application the user picked.
//!
//! The launcher runs it in place of itself, in a systemd scope named after
//! the application (see [`crate::scope`]), with the activation token the
//! compositor gave the launcher, so the application's window is focused
//! when it opens.

use std::process::Command;

use super::apps::App;

/// The command line that runs `app`: in `terminal` (canoe's
/// `terminal_cmd`) if it runs in a terminal, with xterm's `-e` before it,
/// which most terminals take the same way, and those that don't, like foot,
/// ignore.
pub fn command_line(app: &App, terminal: &[String]) -> Vec<String> {
    if !app.terminal || terminal.is_empty() {
        return app.exec.clone();
    }
    let mut argv = terminal.to_vec();
    argv.push("-e".to_string());
    argv.extend(app.exec.iter().cloned());
    argv
}

/// Run `app` in place of this process, with the activation `token` if the
/// compositor gave one. Returns only if it can't, with the exit status to
/// leave with.
pub fn exec(app: &App, terminal: &[String], token: Option<&str>) -> i32 {
    let argv = command_line(app, terminal);
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    if let Some(dir) = &app.working_dir {
        cmd.current_dir(dir);
    }
    // Don't hand on a token meant for the launcher itself.
    for name in ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
        match token {
            Some(token) => cmd.env(name, token),
            None => cmd.env_remove(name),
        };
    }
    crate::scope::exec_in_scope(&app.id, cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vim(terminal: bool) -> App {
        App {
            id: "vim".to_string(),
            name: "Vim".to_string(),
            generic_name: None,
            keywords: Vec::new(),
            icon: None,
            exec: vec!["vim".to_string(), "-p".to_string()],
            terminal,
            working_dir: None,
        }
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn apps_run_as_their_exec_line_says() {
        assert_eq!(
            command_line(&vim(false), &strings(&["foot"])),
            strings(&["vim", "-p"])
        );
    }

    #[test]
    fn terminal_apps_run_in_the_terminal_with_dash_e() {
        assert_eq!(
            command_line(
                &vim(true),
                &strings(&["ghostty", "--gtk-single-instance=false"])
            ),
            strings(&["ghostty", "--gtk-single-instance=false", "-e", "vim", "-p"])
        );
    }

    #[test]
    fn terminal_apps_run_by_themselves_without_a_terminal() {
        assert_eq!(command_line(&vim(true), &[]), strings(&["vim", "-p"]));
    }
}
