//! Ending the session, or the computer's run: Log Out, Power Off and
//! Reboot, which the launcher offers after the applications.
//!
//! Logging out makes the compositor the launcher shows on quit, the same as
//! its own quit binding: canoe-session then stops the graphical session.
//! Stopping `canoe.service` instead would end the wrong session from a
//! nested canoe, and nothing without a user manager. Powering off and
//! rebooting ask logind on the system bus, which lets polkit ask for a
//! password if it needs one.

use std::os::fd::AsFd;

use nix::sys::signal::{kill, Signal};
use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use nix::unistd::Pid;
use wayland_client::Connection;

use super::apps::App;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAction {
    LogOut,
    PowerOff,
    Reboot,
}

const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";

impl SessionAction {
    /// The entry the launcher lists for it, to find it by.
    pub fn entry(self) -> App {
        let (id, name, icon, keywords): (&str, &str, &str, &[&str]) = match self {
            SessionAction::LogOut => (
                "log-out",
                "Log Out",
                "system-log-out",
                &["logout", "sign out", "exit", "quit", "leave"],
            ),
            SessionAction::PowerOff => (
                "power-off",
                "Power Off",
                "system-shutdown",
                &["shutdown", "shut down", "poweroff", "halt", "turn off"],
            ),
            SessionAction::Reboot => ("reboot", "Reboot", "system-reboot", &["restart"]),
        };
        App {
            id: id.to_string(),
            name: name.to_string(),
            generic_name: None,
            keywords: keywords.iter().map(|word| word.to_string()).collect(),
            icon: Some(icon.to_string()),
            exec: Vec::new(),
            terminal: false,
            working_dir: None,
        }
    }

    /// Do it. `compositor` is the process of the compositor the launcher
    /// showed on.
    pub fn perform(self, compositor: Option<Pid>) -> Result<(), Box<dyn std::error::Error>> {
        match self {
            SessionAction::LogOut => {
                let pid = compositor.ok_or("no compositor to quit")?;
                kill(pid, Signal::SIGTERM)?;
            }
            SessionAction::PowerOff => logind_call("PowerOff")?,
            SessionAction::Reboot => logind_call("Reboot")?,
        }
        Ok(())
    }
}

/// The process of the compositor at the other end of `connection`.
pub fn compositor_pid(connection: &Connection) -> Option<Pid> {
    let backend = connection.backend();
    let credentials = getsockopt(&backend.poll_fd().as_fd(), PeerCredentials).ok()?;
    Some(Pid::from_raw(credentials.pid()))
}

/// The actions to offer, in the order to list them: logging out if the
/// compositor is known, powering off and rebooting if logind allows them.
pub fn available(compositor: Option<Pid>) -> Vec<SessionAction> {
    let mut actions = Vec::new();
    if compositor.is_some() {
        actions.push(SessionAction::LogOut);
    }
    let Ok(system) = zbus::blocking::Connection::system() else {
        return actions;
    };
    let allows = |method: &str| {
        system
            .call_method(Some(LOGIND), LOGIND_PATH, Some(LOGIND_MANAGER), method, &())
            .ok()
            .and_then(|reply| reply.body().deserialize::<String>().ok())
            .is_some_and(|answer| allowed(&answer))
    };
    if allows("CanPowerOff") {
        actions.push(SessionAction::PowerOff);
    }
    if allows("CanReboot") {
        actions.push(SessionAction::Reboot);
    }
    actions
}

/// Whether logind's answer to `CanPowerOff` or `CanReboot` lets the user
/// do it: right away, or once polkit has asked.
fn allowed(answer: &str) -> bool {
    matches!(answer, "yes" | "challenge")
}

/// Ask logind to power off or reboot, letting polkit ask for a password.
fn logind_call(method: &str) -> zbus::Result<()> {
    let system = zbus::blocking::Connection::system()?;
    let interactive = true;
    system.call_method(
        Some(LOGIND),
        LOGIND_PATH,
        Some(LOGIND_MANAGER),
        method,
        &(interactive,),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logind_answers_that_allow_it() {
        assert!(allowed("yes"));
        assert!(allowed("challenge"));
        assert!(!allowed("no"));
        assert!(!allowed("na"));
    }

    #[test]
    fn actions_are_found_by_their_other_names() {
        let apps: Vec<App> = [
            SessionAction::LogOut,
            SessionAction::PowerOff,
            SessionAction::Reboot,
        ]
        .map(SessionAction::entry)
        .into();
        let found = |query: &str| -> Vec<String> {
            super::super::matcher::rank(&apps, query)
                .into_iter()
                .map(|i| apps[i].name.clone())
                .collect()
        };
        assert_eq!(found("shutdown"), vec!["Power Off"]);
        assert_eq!(found("restart"), vec!["Reboot"]);
        assert_eq!(found("sign out"), vec!["Log Out"]);
    }
}
