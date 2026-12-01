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
//!
//! The session is the one libseat took, named by `XDG_SESSION_ID`, which
//! canoe-session hands to canoe.service; canoe as a service runs outside the
//! session, so logind can't tell it by its process.
//!
//! The bus connection brings zbus's executor thread, and everything on the
//! bus happens there: calls are spawned onto it and never awaited by the
//! event loop, and signals come back to the event loop through a channel.

use futures_util::StreamExt;
use smithay::reexports::calloop::channel::{self, Channel, Event, Sender};
use smithay::reexports::calloop::{LoopHandle, RegistrationToken};
use zbus::message::Type as MessageType;
use zbus::zvariant::OwnedObjectPath;
use zbus::MatchRule;

use smithay::reexports::wayland_server::Resource;

use super::{LockState, State};

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";

/// What comes from the bus to the event loop.
#[derive(Debug)]
enum Message {
    /// logind's object for canoe's session.
    Session(OwnedObjectPath),
    /// `loginctl lock-session`.
    Lock,
}

/// The connection to logind.
pub struct Logind {
    connection: zbus::Connection,
    channel: RegistrationToken,
    /// The session's object, once logind told it.
    session: Option<OwnedObjectPath>,
    /// What logind should say of the session.
    locked: bool,
    /// What logind was last told.
    told_locked: Option<bool>,
}

impl Logind {
    /// Connect to logind and find canoe's session.
    pub fn start(handle: &LoopHandle<'static, State>) -> Result<Self, String> {
        let connection = zbus::blocking::Connection::system()
            .map_err(|e| format!("can't connect to the system bus: {e}"))?
            .into_inner();
        let (sender, receiver): (Sender<Message>, Channel<Message>) = channel::channel();
        let channel = handle
            .insert_source(receiver, |event, _, state| {
                if let Event::Msg(message) = event {
                    state.logind_message(message);
                }
            })
            .map_err(|e| e.to_string())?;

        match std::env::var("XDG_SESSION_ID") {
            Ok(id) if !id.is_empty() => {
                let task = watch_session(connection.clone(), id, sender);
                connection
                    .executor()
                    .spawn(task, "canoe logind session")
                    .detach();
            }
            _ => eprintln!("canoe: no XDG_SESSION_ID, so logind won't hear of locking"),
        }

        Ok(Logind {
            connection,
            channel,
            session: None,
            locked: false,
            told_locked: None,
        })
    }

    pub fn stop(self, handle: &LoopHandle<'static, State>) {
        handle.remove(self.channel);
    }

    /// Tell logind what changed of the session since it was last told.
    fn update(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.told_locked != Some(self.locked) {
            self.told_locked = Some(self.locked);
            self.call(session, SESSION, "SetLockedHint", self.locked);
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
        let task = async move {
            let reply = connection
                .call_method(Some(LOGIND), &path, Some(interface), method, &(arg,))
                .await;
            if let Err(e) = reply {
                eprintln!("canoe: logind {method}({arg}) failed: {e}");
            }
        };
        self.connection.executor().spawn(task, method).detach();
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
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender(LOGIND)
        .and_then(|b| b.path(session.clone()))
        .and_then(|b| b.interface(SESSION))
        .and_then(|b| b.member("Lock"))
        .map(|b| b.build());
    let stream = match rule {
        Ok(rule) => zbus::MessageStream::for_match_rule(rule, &connection, None).await,
        Err(e) => Err(e),
    };
    let mut stream = match stream {
        Ok(stream) => stream,
        Err(e) => {
            eprintln!("canoe: can't hear logind's Lock signal: {e}");
            return;
        }
    };
    if sender.send(Message::Session(session)).is_err() {
        return;
    }
    while let Some(message) = stream.next().await {
        if message.is_ok() && sender.send(Message::Lock).is_err() {
            return;
        }
    }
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
    }

    fn logind_message(&mut self, message: Message) {
        match message {
            Message::Session(path) => {
                if let Some(logind) = self.logind.as_mut() {
                    logind.session = Some(path);
                    logind.update();
                }
            }
            Message::Lock => {
                let _ = self.start_locker();
            }
        }
    }

    /// Run `lock_cmd`, unless a locker has the session already: what
    /// `loginctl lock-session`, the lock binding and `canoe lock` do.
    pub fn start_locker(&mut self) -> Result<(), String> {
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

    /// The locker's lock is up: tell logind.
    pub fn logind_locked(&mut self, locked: bool) {
        if let Some(logind) = self.logind.as_mut() {
            logind.locked = locked;
            logind.update();
        }
    }
}
