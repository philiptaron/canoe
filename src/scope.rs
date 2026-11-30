//! Running programs in systemd scopes of their own.
//!
//! What canoe starts would otherwise stay in canoe's own cgroup: in
//! `canoe.service` when canoe runs as a systemd user service, where stopping
//! canoe stops them too and their memory counts as canoe's. Like other
//! desktops, canoe puts each program in a transient scope named after it,
//! `app-<id>-<pid>.scope`, as systemd's naming convention for apps has it
//! (`docs/DESKTOP_ENVIRONMENTS.md` in systemd). The user manager puts such
//! scopes in `app.slice`.
//!
//! A scope takes processes that already run, so a program has to be moved
//! into one before it starts processes of its own, which would otherwise
//! stay behind. Canoe can't wait for that in its event loop, so it doesn't
//! run the program directly: it runs itself as
//! `canoe --in-scope <id> -- <program> <args>`, which asks the user manager
//! over D-Bus for a scope holding its own process, waits until it is in it,
//! and only then executes the program in its place. Without a user manager,
//! it executes the program right away.

use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use zbus::zvariant::Value;

/// The command-line flag of the helper (see the module documentation).
pub const FLAG: &str = "--in-scope";

/// How long the helper waits to be moved into its scope before it executes
/// the program anyway.
const MOVE_TIMEOUT: Duration = Duration::from_secs(1);

/// A command that runs `argv` in a scope of its own named after `app_id`.
/// The helper passes its environment, working directory, standard input and
/// output on to the program. Its standard error is for its own complaints;
/// the program's goes nowhere.
pub fn command(app_id: &str, argv: &[String]) -> Command {
    let mut cmd = Command::new("/proc/self/exe");
    cmd.arg0("canoe").arg(FLAG).arg(app_id).arg("--").args(argv);
    cmd
}

/// The name a program goes by in its scope's name: the file name of
/// `program`.
pub fn app_id_of(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// The helper, `canoe --in-scope <id> -- <program> <args>`, given the
/// arguments after the flag. Returns only if the program can't be executed,
/// with the exit status to leave with.
pub fn run(args: Vec<String>) -> i32 {
    let Some((app_id, argv)) = parse_args(&args) else {
        eprintln!("canoe: usage: canoe {FLAG} <app-id> -- <program> [args...]");
        return 2;
    };
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    exec_in_scope(app_id, cmd)
}

/// Execute `cmd` in place of this process, in a new scope named after
/// `app_id`, or without one if the user manager doesn't make one. Its
/// standard error goes nowhere; this process's says why it couldn't run.
/// Returns only if it couldn't, with the exit status to leave with.
pub fn exec_in_scope(app_id: &str, mut cmd: Command) -> i32 {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let description = std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(|arg| arg.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    if let Err(e) = enter_scope(app_id, &description) {
        eprintln!("canoe: running {program} without a scope of its own: {e}");
    }
    // exec() replaces standard error before it tries to run the program, so
    // keep this one to say why it couldn't.
    let stderr = std::io::stderr().as_fd().try_clone_to_owned();
    let e = cmd.stderr(Stdio::null()).exec();
    if let Ok(stderr) = stderr {
        let _ = writeln!(File::from(stderr), "canoe: failed to run {program}: {e}");
    }
    127
}

/// The app id and the command line of the helper's arguments.
fn parse_args(args: &[String]) -> Option<(&str, &[String])> {
    match args {
        [app_id, dashes, argv @ ..] if dashes == "--" && !argv.is_empty() => {
            Some((app_id.as_str(), argv))
        }
        _ => None,
    }
}

/// Move this process into a new scope for `app_id`, and wait until it is in
/// it.
fn enter_scope(app_id: &str, description: &str) -> Result<(), Box<dyn std::error::Error>> {
    let pid = std::process::id();
    let unit = unit_name(app_id, pid);
    let connection = zbus::blocking::Connection::session()?;
    let properties: Vec<(&str, Value)> = vec![
        ("Description", Value::from(description)),
        ("PIDs", Value::from(vec![pid])),
        // Don't keep a failed scope around until someone resets it.
        ("CollectMode", Value::from("inactive-or-failed")),
    ];
    let auxiliary: Vec<(&str, Vec<(&str, Value)>)> = Vec::new();
    connection.call_method(
        Some("org.freedesktop.systemd1"),
        "/org/freedesktop/systemd1",
        Some("org.freedesktop.systemd1.Manager"),
        "StartTransientUnit",
        &(unit.as_str(), "fail", properties, auxiliary),
    )?;

    // The reply only says the start job is queued. The process moves when
    // the job runs, so wait until the kernel says it is in the scope.
    let deadline = Instant::now() + MOVE_TIMEOUT;
    loop {
        let cgroup = std::fs::read_to_string("/proc/self/cgroup")?;
        if in_unit(&cgroup, &unit) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("not moved into {unit} within {MOVE_TIMEOUT:?}").into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The name of the scope for an instance of `app_id`: `app-<id>-<pid>.scope`.
fn unit_name(app_id: &str, pid: u32) -> String {
    format!("app-{}-{pid}.scope", escape(app_id))
}

/// Escape `s` for use in a unit name like `systemd-escape` does: `/` becomes
/// `-`, and a `-`, a leading `.` and every byte other than ASCII letters,
/// digits, `:`, `_` and `.` become `\xNN`. App ids must not contain a raw
/// `-`, which separates the parts of the scope's name.
fn escape(s: &str) -> String {
    let mut escaped = String::with_capacity(s.len());
    for (i, byte) in s.bytes().enumerate() {
        match byte {
            b'/' => escaped.push('-'),
            b'.' if i == 0 => escaped.push_str("\\x2e"),
            b if b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'.') => {
                escaped.push(b as char)
            }
            b => escaped.push_str(&format!("\\x{b:02x}")),
        }
    }
    escaped
}

/// Whether `/proc/self/cgroup` puts the process in `unit`. On the unified
/// hierarchy it has the one line `0::/<path>`; the unit is the path's last
/// component.
fn in_unit(cgroup: &str, unit: &str) -> bool {
    cgroup.lines().any(|line| {
        line.strip_prefix("0::")
            .is_some_and(|path| path.rsplit('/').next() == Some(unit))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn reverse_dns_app_ids_stay_as_they_are() {
        assert_eq!(escape("org.gnome.Evince"), "org.gnome.Evince");
        assert_eq!(escape("com.mitchellh.ghostty"), "com.mitchellh.ghostty");
    }

    #[test]
    fn dashes_and_other_bytes_are_escaped() {
        assert_eq!(
            escape("dbus-update-activation-environment"),
            "dbus\\x2dupdate\\x2dactivation\\x2denvironment"
        );
        assert_eq!(escape("my app"), "my\\x20app");
        assert_eq!(escape("é"), "\\xc3\\xa9");
        assert_eq!(escape(".hidden"), "\\x2ehidden");
        assert_eq!(escape("a/b"), "a-b");
    }

    #[test]
    fn scopes_are_named_after_the_app_and_the_pid() {
        assert_eq!(unit_name("foot", 1234), "app-foot-1234.scope");
        assert_eq!(unit_name("xdg-open", 7), "app-xdg\\x2dopen-7.scope");
    }

    #[test]
    fn app_id_is_the_programs_file_name() {
        assert_eq!(
            app_id_of("/nix/store/abc-ghostty-1.4.0/bin/ghostty"),
            "ghostty"
        );
        assert_eq!(app_id_of("foot"), "foot");
    }

    #[test]
    fn helper_arguments_need_an_app_id_dashes_and_a_program() {
        let args = strings(&["foot", "--", "foot", "-e", "htop"]);
        let (app_id, argv) = parse_args(&args).unwrap();
        assert_eq!(app_id, "foot");
        assert_eq!(argv, strings(&["foot", "-e", "htop"]));

        assert!(parse_args(&strings(&["foot", "--"])).is_none());
        assert!(parse_args(&strings(&["foot", "foot"])).is_none());
        assert!(parse_args(&strings(&[])).is_none());
    }

    #[test]
    fn the_process_is_in_the_unit_its_cgroup_ends_with() {
        let cgroup =
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-foot-1234.scope\n";
        assert!(in_unit(cgroup, "app-foot-1234.scope"));
        assert!(!in_unit(cgroup, "app-foot-123.scope"));
        let service =
            "0::/user.slice/user-1000.slice/user@1000.service/session.slice/canoe.service\n";
        assert!(!in_unit(service, "app-foot-1234.scope"));
    }
}
