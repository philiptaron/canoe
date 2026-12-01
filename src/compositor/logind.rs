//! Canoe's part in its login session, through systemd-logind.
//!
//! logind keeps track of the session canoe shows, and asks and tells it
//! things over the system bus:
//!
//! - Canoe tells it when the session is locked (`LockedHint`), once the
//!   locker's lock is up, and when it is unlocked again.
//! - `loginctl lock-session` (the session's `Lock` signal) starts
//!   `lock_cmd`, unless a locker is up already. `Unlock` is ignored: an
//!   ext-session-lock is only ever unlocked by its locker.
//! - With a locker (`lock_cmd` isn't empty), Canoe holds off sleep with a
//!   delay inhibitor. Before the system sleeps (`PrepareForSleep(true)`),
//!   it starts the locker and lets go of the inhibitor once every output
//!   shows the lock, so the desktop doesn't flash up on waking; or after
//!   [`SLEEP_LOCK_TIMEOUT`], within logind's `InhibitDelayMaxSec`. On
//!   waking it takes the inhibitor again. Without a locker, sleep isn't
//!   delayed at all.
//! - On waking, Canoe starts the outputs over, as some drivers (NVIDIA's)
//!   leave them dark.
//! - Canoe tells it when the session is idle (`IdleHint`): after
//!   `idle_after` seconds without input while nothing holds off idling, and
//!   when input comes again.
//! - Canoe keeps the monitors on while logind has an `idle` block
//!   inhibitor (`systemd-inhibit --what=idle`), and turns them back on
//!   when one is taken (see [`super::display_power`]).
//!
//! The session is the one libseat took, named by `XDG_SESSION_ID`, which
//! canoe-session hands to canoe.service; canoe as a service runs outside the
//! session, so logind can't tell it by its process.
//!
//! The bus connection brings zbus's executor thread, and everything on the
//! bus happens there: calls are spawned onto it and never awaited by the
//! event loop, and signals come back to the event loop through a channel.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use smithay::reexports::calloop::channel::{self, Channel, Event, Sender};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{LoopHandle, RegistrationToken};
use smithay::reexports::wayland_server::Resource;
use zbus::message::Type as MessageType;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::MatchRule;

use super::{LockState, State};

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// How long the system's sleep waits for the lock to show, at most. Under
/// logind's `InhibitDelayMaxSec`, 5 seconds unless configured otherwise,
/// after which it sleeps anyway.
const SLEEP_LOCK_TIMEOUT: Duration = Duration::from_secs(4);

/// What comes from the bus to the event loop.
#[derive(Debug)]
enum Message {
    /// logind's object for canoe's session.
    Session(OwnedObjectPath),
    /// `loginctl lock-session`.
    Lock,
    /// A delay inhibitor for sleep: sleep waits while it is open.
    SleepInhibitor(OwnedFd),
    /// The system is about to sleep (`true`), or woke (`false`).
    PrepareForSleep(bool),
    /// Whether logind has an `idle` block inhibitor.
    IdleBlocked(bool),
}

/// The connection to logind.
pub struct Logind {
    connection: zbus::Connection,
    sender: Sender<Message>,
    /// The session's object, once logind told it.
    session: Option<OwnedObjectPath>,
    /// What logind should say of the session.
    locked: bool,
    /// What logind was last told.
    told_locked: Option<bool>,
    /// Whether the session is idle, as logind should say.
    idle: bool,
    told_idle: Option<bool>,
    /// When there was input last, or idling was last held off.
    last_activity: Instant,
    /// Makes the session idle once `idle_after` passed since
    /// `last_activity`.
    idle_timer: Option<RegistrationToken>,
    /// Holds off sleep until the lock shows.
    sleep_inhibitor: Option<OwnedFd>,
    /// The system is about to sleep, waiting for the lock to show.
    preparing_sleep: bool,
    /// Lets the system sleep if the lock doesn't show in time.
    sleep_timeout: Option<RegistrationToken>,
}

impl Logind {
    /// Connect to logind, find canoe's session, and hold off sleep.
    pub fn start(handle: &LoopHandle<'static, State>) -> Result<Self, String> {
        let connection = zbus::blocking::Connection::system()
            .map_err(|e| format!("can't connect to the system bus: {e}"))?
            .into_inner();
        let (sender, receiver): (Sender<Message>, Channel<Message>) = channel::channel();
        handle
            .insert_source(receiver, |event, _, state| {
                if let Event::Msg(message) = event {
                    state.logind_message(message);
                }
            })
            .map_err(|e| e.to_string())?;

        let logind = Logind {
            connection,
            sender,
            session: None,
            locked: false,
            told_locked: None,
            idle: false,
            told_idle: None,
            last_activity: Instant::now(),
            idle_timer: None,
            sleep_inhibitor: None,
            preparing_sleep: false,
            sleep_timeout: None,
        };
        match std::env::var("XDG_SESSION_ID") {
            Ok(id) if !id.is_empty() => logind.spawn(
                watch_session(logind.connection.clone(), id, logind.sender.clone()),
                "canoe logind session",
            ),
            _ => eprintln!("canoe: no XDG_SESSION_ID, so logind won't hear of locking"),
        }
        logind.spawn(
            watch_sleep(logind.connection.clone(), logind.sender.clone()),
            "canoe logind sleep",
        );
        logind.spawn(
            watch_idle_block(logind.connection.clone(), logind.sender.clone()),
            "canoe logind idle block",
        );
        Ok(logind)
    }

    fn spawn(&self, task: impl std::future::Future<Output = ()> + Send + 'static, name: &str) {
        self.connection.executor().spawn(task, name).detach();
    }

    /// Tell logind what changed of the session since it was last told.
    fn update(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.told_locked != Some(self.locked) {
            self.told_locked = Some(self.locked);
            self.call(session.clone(), SESSION, "SetLockedHint", self.locked);
        }
        if self.told_idle != Some(self.idle) {
            self.told_idle = Some(self.idle);
            self.call(session, SESSION, "SetIdleHint", self.idle);
        }
    }

    /// Call `method` without waiting for the answer.
    fn call(
        &self,
        path: OwnedObjectPath,
        interface: &'static str,
        method: &'static str,
        arg: bool,
    ) {
        let connection = self.connection.clone();
        self.spawn(
            async move {
                let reply = connection
                    .call_method(Some(LOGIND), &path, Some(interface), method, &(arg,))
                    .await;
                if let Err(e) = reply {
                    eprintln!("canoe: logind {method}({arg}) failed: {e}");
                }
            },
            method,
        );
    }

    /// Ask for a delay inhibitor for sleep.
    fn inhibit_sleep(&self) {
        let connection = self.connection.clone();
        let sender = self.sender.clone();
        self.spawn(
            async move {
                let args = (
                    "sleep",
                    "Canoe",
                    "Lock the screen before the system sleeps",
                    "delay",
                );
                let reply = connection
                    .call_method(Some(LOGIND), MANAGER_PATH, Some(MANAGER), "Inhibit", &args)
                    .await;
                match reply.and_then(|r| r.body().deserialize::<zbus::zvariant::OwnedFd>()) {
                    Ok(fd) => {
                        let _ = sender.send(Message::SleepInhibitor(fd.into()));
                    }
                    Err(e) => eprintln!("canoe: can't hold off sleep to lock first: {e}"),
                }
            },
            "Inhibit",
        );
    }
}

/// Find the session `id`, then pass on its `Lock` signals.
async fn watch_session(connection: zbus::Connection, id: String, sender: Sender<Message>) {
    let reply = connection
        .call_method(
            Some(LOGIND),
            MANAGER_PATH,
            Some(MANAGER),
            "GetSession",
            &(id.as_str(),),
        )
        .await;
    let session: OwnedObjectPath = match reply.and_then(|r| r.body().deserialize()) {
        Ok(path) => path,
        Err(e) => {
            eprintln!("canoe: logind doesn't know session {id}: {e}");
            return;
        }
    };
    let mut signals = match signals(&connection, session.clone(), SESSION, "Lock").await {
        Ok(signals) => signals,
        Err(e) => {
            eprintln!("canoe: can't hear logind's Lock signal: {e}");
            return;
        }
    };
    if sender.send(Message::Session(session)).is_err() {
        return;
    }
    while let Some(message) = signals.next().await {
        if message.is_ok() && sender.send(Message::Lock).is_err() {
            return;
        }
    }
}

/// Pass on logind's `PrepareForSleep` signals.
async fn watch_sleep(connection: zbus::Connection, sender: Sender<Message>) {
    let path = OwnedObjectPath::try_from(MANAGER_PATH).expect("a valid object path");
    let mut signals = match signals(&connection, path, MANAGER, "PrepareForSleep").await {
        Ok(signals) => signals,
        Err(e) => {
            eprintln!("canoe: can't hear logind's PrepareForSleep signal: {e}");
            return;
        }
    };
    while let Some(message) = signals.next().await {
        let Ok(sleeping) = message.and_then(|m| m.body().deserialize::<bool>()) else {
            continue;
        };
        if sender.send(Message::PrepareForSleep(sleeping)).is_err() {
            return;
        }
    }
}

/// Pass on whether logind has an `idle` block inhibitor, at first and
/// whenever its `BlockInhibited` changes.
async fn watch_idle_block(connection: zbus::Connection, sender: Sender<Message>) {
    let path = OwnedObjectPath::try_from(MANAGER_PATH).expect("a valid object path");
    let mut changes = match signals(&connection, path, PROPERTIES, "PropertiesChanged").await {
        Ok(changes) => changes,
        Err(e) => {
            eprintln!("canoe: can't hear logind's inhibitors change: {e}");
            return;
        }
    };
    loop {
        match idle_blocked(&connection).await {
            Ok(blocked) => {
                if sender.send(Message::IdleBlocked(blocked)).is_err() {
                    return;
                }
            }
            Err(e) => {
                eprintln!("canoe: can't read logind's inhibitors: {e}");
                return;
            }
        }
        // Until the next change of BlockInhibited, with or without its
        // value along.
        loop {
            let Some(message) = changes.next().await else {
                return;
            };
            let Ok(message) = message else {
                continue;
            };
            let body = message.body();
            let Ok((interface, changed, invalidated)) =
                body.deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
            else {
                continue;
            };
            if interface == MANAGER
                && (changed.contains_key("BlockInhibited")
                    || invalidated.iter().any(|name| name == "BlockInhibited"))
            {
                break;
            }
        }
    }
}

/// Whether logind's `BlockInhibited` (e.g. `sleep:idle`) holds off idling.
async fn idle_blocked(connection: &zbus::Connection) -> zbus::Result<bool> {
    let reply = connection
        .call_method(
            Some(LOGIND),
            MANAGER_PATH,
            Some(PROPERTIES),
            "Get",
            &(MANAGER, "BlockInhibited"),
        )
        .await?;
    let value: OwnedValue = reply.body().deserialize()?;
    let what = String::try_from(value)?;
    Ok(what.split(':').any(|what| what == "idle"))
}

/// The signals `member` of `interface` that logind sends from `path`.
async fn signals(
    connection: &zbus::Connection,
    path: OwnedObjectPath,
    interface: &'static str,
    member: &'static str,
) -> zbus::Result<zbus::MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender(LOGIND)?
        .path(path)?
        .interface(interface)?
        .member(member)?
        .build();
    zbus::MessageStream::for_match_rule(rule, connection, None).await
}

impl State {
    /// Connect to logind, if not connected yet.
    pub fn start_logind(&mut self) {
        if self.logind.is_some() {
            return;
        }
        match Logind::start(&self.loop_handle) {
            Ok(logind) => self.logind = Some(logind),
            Err(e) => eprintln!("canoe: logind unavailable: {e}"),
        }
        self.apply_lock_config();
        self.arm_idle_timer();
    }

    /// Whether there is a locker to run: `lock_cmd` isn't empty.
    fn has_locker(&self) -> bool {
        !self.context.borrow().config.lock_cmd.is_empty()
    }

    /// Hold off sleep while there is a locker to run before it, and only
    /// then: without one, sleep isn't delayed at all.
    pub fn apply_lock_config(&mut self) {
        let has_locker = self.has_locker();
        let Some(logind) = self.logind.as_mut() else {
            return;
        };
        // Waking takes the inhibitor again, as this says.
        if logind.preparing_sleep {
            return;
        }
        if !has_locker {
            logind.sleep_inhibitor = None;
        } else if logind.sleep_inhibitor.is_none() {
            logind.inhibit_sleep();
        }
    }

    /// There was input: the session isn't idle.
    pub fn note_activity(&mut self) {
        self.idle_notifier_state.notify_activity(&self.seat);
        self.not_idle();
    }

    /// Programs holding off idling came or went: the session isn't idle,
    /// and it goes idle `idle_after` from now at the earliest.
    pub fn idle_inhibitors_changed(&mut self) {
        self.not_idle();
    }

    fn not_idle(&mut self) {
        let Some(logind) = self.logind.as_mut() else {
            return;
        };
        logind.last_activity = Instant::now();
        if logind.idle {
            logind.idle = false;
            logind.update();
            self.arm_idle_timer();
        }
    }

    /// `idle_after`, unless it is 0, which never makes the session idle.
    fn idle_after(&self) -> Option<Duration> {
        let seconds = self.context.borrow().config.idle_after;
        (seconds > 0).then(|| Duration::from_secs(seconds))
    }

    /// Make the session idle once `idle_after` passed without input, if it
    /// isn't idle or waiting for that already.
    fn arm_idle_timer(&mut self) {
        let Some(after) = self.idle_after() else {
            return;
        };
        let Some(logind) = self.logind.as_ref() else {
            return;
        };
        if logind.idle || logind.idle_timer.is_some() {
            return;
        }
        let timer = Timer::from_deadline(logind.last_activity + after);
        let token = self
            .loop_handle
            .insert_source(timer, |_, _, state| state.idle_timer_fired())
            .ok();
        if let Some(logind) = self.logind.as_mut() {
            logind.idle_timer = token;
        }
    }

    fn idle_timer_fired(&mut self) -> TimeoutAction {
        let after = self.idle_after();
        let inhibited = !self.idle_inhibitors.is_empty();
        let Some(logind) = self.logind.as_mut() else {
            return TimeoutAction::Drop;
        };
        let Some(after) = after else {
            logind.idle_timer = None;
            return TimeoutAction::Drop;
        };
        // Input since pushed the deadline back; a program holding off
        // idling postpones it by another `idle_after`.
        if inhibited {
            logind.last_activity = Instant::now();
        }
        let deadline = logind.last_activity + after;
        if Instant::now() < deadline {
            return TimeoutAction::ToInstant(deadline);
        }
        logind.idle_timer = None;
        logind.idle = true;
        logind.update();
        TimeoutAction::Drop
    }

    /// `idle_after` may have changed: count it from the last input again.
    pub fn apply_idle_config(&mut self) {
        let Some(logind) = self.logind.as_mut() else {
            return;
        };
        if let Some(timer) = logind.idle_timer.take() {
            self.loop_handle.remove(timer);
        }
        if self.idle_after().is_none() {
            self.not_idle();
        }
        self.arm_idle_timer();
    }

    fn logind_message(&mut self, message: Message) {
        let has_locker = self.has_locker();
        let Some(logind) = self.logind.as_mut() else {
            return;
        };
        match message {
            Message::Session(path) => {
                logind.session = Some(path);
                logind.update();
            }
            Message::Lock => {
                let _ = self.start_locker();
            }
            // An inhibitor asked for while already preparing to sleep is
            // let go right away: closing it is all it is good for.
            Message::SleepInhibitor(fd) => {
                if !logind.preparing_sleep && has_locker {
                    logind.sleep_inhibitor = Some(fd);
                }
            }
            Message::PrepareForSleep(true) => self.prepare_for_sleep(),
            Message::PrepareForSleep(false) => self.woke(),
            Message::IdleBlocked(blocked) => self.set_idle_blocked(blocked),
        }
    }

    /// Run `lock_cmd`, unless a locker has the session already or there is
    /// none to run: what `loginctl lock-session`, the lock binding and
    /// `canoe lock` do.
    pub fn start_locker(&mut self) -> Result<(), String> {
        if !self.has_locker() {
            return Err("there is no screen locker: lock_cmd is empty".to_string());
        }
        let locked = self.lock_state != LockState::Unlocked
            || self
                .session_lock
                .as_ref()
                .is_some_and(|lock| lock.is_alive());
        if locked {
            return Err("the screen is already locked".to_string());
        }
        let context = self.context.borrow();
        context.spawn(&context.config.lock_cmd);
        Ok(())
    }

    /// The locker's lock is up (or was let go): tell logind.
    pub fn logind_locked(&mut self, locked: bool) {
        if let Some(logind) = self.logind.as_mut() {
            logind.locked = locked;
            logind.update();
        }
    }

    /// The system is about to sleep: lock the session, then let it sleep.
    fn prepare_for_sleep(&mut self) {
        let Some(logind) = self.logind.as_mut() else {
            return;
        };
        logind.preparing_sleep = true;
        // Without an inhibitor the system won't wait for the lock, but it
        // may still be up by the time the system wakes. Locked already is
        // as good.
        let _ = self.start_locker();
        if self
            .logind
            .as_ref()
            .is_some_and(|l| l.sleep_inhibitor.is_none())
        {
            return;
        }
        let timeout = self
            .loop_handle
            .insert_source(Timer::from_duration(SLEEP_LOCK_TIMEOUT), |_, _, state| {
                if let Some(logind) = state.logind.as_mut() {
                    logind.sleep_timeout = None;
                }
                eprintln!("canoe: the lock didn't show in time, letting the system sleep");
                state.let_sleep();
                TimeoutAction::Drop
            })
            .ok();
        if let Some(logind) = self.logind.as_mut() {
            logind.sleep_timeout = timeout;
        }
        // The lock may be up already; draw it anyway, to be sure the screen
        // shows it.
        self.queue_redraw_all();
        self.lock_maybe_shown();
    }

    /// Check whether the lock shows on every output now, to let the system
    /// sleep once it does.
    pub fn lock_maybe_shown(&mut self) {
        let waiting = self
            .logind
            .as_ref()
            .is_some_and(|l| l.preparing_sleep && l.sleep_inhibitor.is_some());
        if waiting && self.lock_on_screen() {
            self.let_sleep();
        }
    }

    /// Let go of the sleep inhibitor.
    fn let_sleep(&mut self) {
        let Some(logind) = self.logind.as_mut() else {
            return;
        };
        logind.sleep_inhibitor = None;
        if let Some(timeout) = logind.sleep_timeout.take() {
            self.loop_handle.remove(timeout);
        }
    }

    /// The system woke: hold off the next sleep, and show the outputs.
    fn woke(&mut self) {
        self.let_sleep();
        let Some(logind) = self.logind.as_mut() else {
            return;
        };
        logind.preparing_sleep = false;
        self.apply_lock_config();
        super::backend::udev::reclaim_display(self);
        self.display_activity("woke from sleep");
    }
}
