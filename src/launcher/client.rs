//! The launcher's window: a window like any other, which canoe decorates
//! and, as it can't be resized, opens in the middle of the output. It
//! closes when it loses the keyboard, as a menu would.
//!
//! Picking an application asks the compositor for an activation token
//! first, so the application's window can take the focus when it opens.
//! Then the window goes away and the launcher runs the application in its
//! place (see [`super::launch`]).

use std::time::Duration;

use smithay_client_toolkit::activation::{ActivationHandler, ActivationState, RequestData};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape, WpCursorShapeDeviceV1,
};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers};
use smithay_client_toolkit::seat::pointer::cursor_shape::CursorShapeManager;
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::xdg::window::{
    Window, WindowConfigure, WindowDecorations, WindowHandler,
};
use smithay_client_toolkit::shell::xdg::XdgShell;
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::slot::{Buffer, SlotPool};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{
    delegate_activation, delegate_compositor, delegate_keyboard, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm, delegate_xdg_shell, delegate_xdg_window,
    registry_handlers,
};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface};
use wayland_client::{Connection, QueueHandle};

use super::model::{Choice, Key, Model, Outcome};
use super::view::{self, Icons, Layout, Theme};
use crate::canoe::scale::Scale;

/// The window's app ID, which rules and other tools see.
const APP_ID: &str = "canoe-launcher";
/// What the window's titlebar says.
const TITLE: &str = "Start";

/// How long to wait for the compositor's activation token before running
/// the application without one.
const TOKEN_TIMEOUT: Duration = Duration::from_millis(500);

/// `BTN_LEFT` of `linux/input-event-codes.h`.
const BTN_LEFT: u32 = 0x110;

/// What the user picked, and the activation token for it if the
/// compositor gave one.
pub struct Picked {
    pub choice: Choice,
    pub token: Option<String>,
}

/// How the launcher ended.
enum Ending {
    /// Run the application at this index, with the activation token if
    /// the compositor gave one.
    Run(usize, Option<String>),
    Cancel,
}

/// Show the launcher on `connection` until the user picks something, or
/// closes it, which picks nothing.
pub fn show(
    connection: Connection,
    model: Model,
    theme: Theme,
) -> Result<Option<Picked>, Box<dyn std::error::Error>> {
    let (globals, queue) = registry_queue_init(&connection)?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<Launcher> = EventLoop::try_new()?;
    WaylandSource::new(connection.clone(), queue).insert(event_loop.handle())?;

    let compositor = CompositorState::bind(&globals, &qh)?;
    let xdg_shell = XdgShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;

    let layout = Layout::new(&theme);
    let surface = compositor.create_surface(&qh);
    let window = xdg_shell.create_window(surface, WindowDecorations::RequestServer, &qh);
    window.set_title(TITLE);
    window.set_app_id(APP_ID);
    let size = Some((layout.width as u32, layout.height as u32));
    window.set_min_size(size);
    window.set_max_size(size);
    window.commit();

    let pool = SlotPool::new((layout.width * layout.height * 4) as usize, &shm)?;
    let mut launcher = Launcher {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        activation: ActivationState::bind(&globals, &qh).ok(),
        cursor_shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        loop_handle: event_loop.handle(),
        qh: qh.clone(),
        window,
        pool,
        buffer: None,
        configured: false,
        scale: 1,
        layout,
        theme,
        model,
        icons: Icons::default(),
        keyboard: None,
        pointer: None,
        cursor_shape: None,
        seat: None,
        modifiers: Modifiers::default(),
        serial: None,
        pointer_position: (0.0, 0.0),
        awaiting_token: None,
        ending: None,
    };

    while launcher.ending.is_none() {
        event_loop.dispatch(None, &mut launcher)?;
    }
    let picked = match launcher.ending.take() {
        Some(Ending::Run(index, token)) => launcher
            .model
            .choice(index)
            .map(|choice| Picked { choice, token }),
        _ => None,
    };
    // Take the window away before the application starts.
    drop(launcher);
    drop(event_loop);
    connection.flush()?;
    Ok(picked)
}

struct Launcher {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    shm: Shm,
    activation: Option<ActivationState>,
    cursor_shapes: Option<CursorShapeManager>,
    loop_handle: LoopHandle<'static, Launcher>,
    qh: QueueHandle<Launcher>,

    window: Window,
    pool: SlotPool,
    /// The buffer last attached, kept until the compositor is done with it.
    buffer: Option<Buffer>,
    configured: bool,
    /// The surface's buffer scale.
    scale: i32,
    layout: Layout,
    theme: Theme,
    model: Model,
    icons: Icons,

    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    cursor_shape: Option<WpCursorShapeDeviceV1>,
    seat: Option<wl_seat::WlSeat>,
    modifiers: Modifiers,
    /// The serial of the last key or button press, for the activation
    /// token.
    serial: Option<u32>,
    pointer_position: (f64, f64),
    /// The application to run once the activation token comes.
    awaiting_token: Option<usize>,
    ending: Option<Ending>,
}

impl Launcher {
    fn draw(&mut self) {
        if !self.configured {
            return;
        }
        let scale = Scale::new(self.scale as f64);
        let width = scale.px(self.layout.width);
        let height = scale.px(self.layout.height);
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(width, height, width * 4, wl_shm::Format::Argb8888)
        else {
            return;
        };
        view::draw(
            canvas,
            scale,
            &self.layout,
            &self.theme,
            &self.model,
            &mut self.icons,
        );
        let surface = self.window.wl_surface();
        surface.set_buffer_scale(self.scale);
        surface.damage_buffer(0, 0, width, height);
        if buffer.attach_to(surface).is_err() {
            return;
        }
        surface.commit();
        self.buffer = Some(buffer);
    }

    fn apply(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Unchanged => {}
            Outcome::Redraw => self.draw(),
            Outcome::Cancel => self.ending = Some(Ending::Cancel),
            Outcome::Run(index) => self.run(index),
        }
    }

    /// Run the entry at `index`: an application once the compositor gave a
    /// token for it, or right away if it can't; a session action right
    /// away.
    fn run(&mut self, index: usize) {
        if self.awaiting_token.is_some() {
            return;
        }
        let app = match self.model.choice(index) {
            Some(Choice::App(app)) => app,
            _ => {
                self.ending = Some(Ending::Run(index, None));
                return;
            }
        };
        let (Some(activation), Some(seat), Some(serial)) =
            (&self.activation, &self.seat, self.serial)
        else {
            self.ending = Some(Ending::Run(index, None));
            return;
        };
        activation.request_token(
            &self.qh,
            RequestData {
                app_id: Some(app.id),
                seat_and_serial: Some((seat.clone(), serial)),
                surface: Some(self.window.wl_surface().clone()),
            },
        );
        self.awaiting_token = Some(index);
        let timer = Timer::from_duration(TOKEN_TIMEOUT);
        let _ = self
            .loop_handle
            .insert_source(timer, move |_, _, launcher| {
                if launcher.ending.is_none() {
                    launcher.ending = Some(Ending::Run(index, None));
                }
                TimeoutAction::Drop
            });
    }

    fn key(&mut self, event: KeyEvent) {
        if self.awaiting_token.is_some() {
            return;
        }
        let Some(key) = key_for(&event, self.modifiers) else {
            return;
        };
        let outcome = self.model.key(key);
        self.apply(outcome);
    }
}

/// What a key press does, if anything.
fn key_for(event: &KeyEvent, modifiers: Modifiers) -> Option<Key> {
    if modifiers.ctrl {
        return match event.keysym {
            Keysym::w | Keysym::BackSpace => Some(Key::DeleteWord),
            Keysym::u => Some(Key::DeleteToStart),
            Keysym::a => Some(Key::Home),
            Keysym::e => Some(Key::End),
            Keysym::p => Some(Key::Previous),
            Keysym::n => Some(Key::Next),
            Keysym::c | Keysym::g | Keysym::bracketleft => Some(Key::Cancel),
            Keysym::j | Keysym::m => Some(Key::Run),
            _ => None,
        };
    }
    Some(match event.keysym {
        Keysym::Escape => Key::Cancel,
        Keysym::Return | Keysym::KP_Enter => Key::Run,
        Keysym::BackSpace => Key::Backspace,
        Keysym::Delete | Keysym::KP_Delete => Key::Delete,
        Keysym::Left | Keysym::KP_Left => Key::Left,
        Keysym::Right | Keysym::KP_Right => Key::Right,
        Keysym::Home | Keysym::KP_Home => Key::Home,
        Keysym::End | Keysym::KP_End => Key::End,
        Keysym::Up | Keysym::KP_Up | Keysym::ISO_Left_Tab => Key::Previous,
        Keysym::Tab if modifiers.shift => Key::Previous,
        Keysym::Down | Keysym::KP_Down | Keysym::Tab => Key::Next,
        Keysym::Page_Up | Keysym::KP_Page_Up => Key::PageUp,
        Keysym::Page_Down | Keysym::KP_Page_Down => Key::PageDown,
        _ if modifiers.alt || modifiers.logo => return None,
        _ => Key::Text(event.utf8.clone()?),
    })
}

impl CompositorHandler for Launcher {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if new_factor != self.scale {
            self.scale = new_factor.max(1);
            self.draw();
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for Launcher {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for Launcher {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.ending = Some(Ending::Cancel);
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Window,
        _: WindowConfigure,
        _: u32,
    ) {
        // The window has one size, whatever the compositor suggests.
        self.configured = true;
        self.draw();
    }
}

impl SeatHandler for Launcher {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let repeat = Box::new(
                |launcher: &mut Launcher, _: &wl_keyboard::WlKeyboard, event| {
                    launcher.key(event);
                },
            );
            if let Ok(keyboard) = self.seats.get_keyboard_with_repeat(
                qh,
                &seat,
                None,
                self.loop_handle.clone(),
                repeat,
            ) {
                self.keyboard = Some(keyboard);
                self.seat = Some(seat.clone());
            }
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            if let Ok(pointer) = self.seats.get_pointer(qh, &seat) {
                self.cursor_shape = self
                    .cursor_shapes
                    .as_ref()
                    .map(|shapes| shapes.get_shape_device(&pointer, qh));
                self.pointer = Some(pointer);
            }
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard {
            if let Some(keyboard) = self.keyboard.take() {
                keyboard.release();
            }
        }
        if capability == Capability::Pointer {
            if let Some(device) = self.cursor_shape.take() {
                device.destroy();
            }
            if let Some(pointer) = self.pointer.take() {
                pointer.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for Launcher {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        serial: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        self.serial = Some(serial);
    }

    /// Another window took the keyboard: close, as a menu would, unless
    /// what was picked is about to run.
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        if self.awaiting_token.is_none() && self.ending.is_none() {
            self.ending = Some(Ending::Cancel);
        }
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        self.serial = Some(serial);
        self.key(event);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl PointerHandler for Launcher {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            self.pointer_position = event.position;
            let (x, y) = event.position;
            match event.kind {
                PointerEventKind::Enter { serial } => {
                    if let Some(device) = &self.cursor_shape {
                        device.set_shape(serial, Shape::Default);
                    }
                }
                PointerEventKind::Motion { .. } => {
                    let separator = view::separator_row(&self.model);
                    if let Some(row) = self.layout.row_at(x, y, separator) {
                        let outcome = self.model.select_row(row);
                        self.apply(outcome);
                    }
                }
                PointerEventKind::Press { button, serial, .. } if button == BTN_LEFT => {
                    let separator = view::separator_row(&self.model);
                    if let Some(row) = self.layout.row_at(x, y, separator) {
                        self.serial = Some(serial);
                        let outcome = self.model.select_row(row);
                        self.apply(outcome);
                        let outcome = self.model.key(Key::Run);
                        self.apply(outcome);
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let rows = if vertical.discrete != 0 {
                        vertical.discrete as isize
                    } else {
                        (vertical.absolute / 15.0).round() as isize
                    };
                    if rows != 0 {
                        let outcome = self.model.scroll(rows);
                        self.apply(outcome);
                    }
                }
                _ => {}
            }
        }
    }
}

impl ActivationHandler for Launcher {
    type RequestData = RequestData;

    fn new_token(&mut self, token: String, _: &RequestData) {
        if let (Some(index), None) = (self.awaiting_token, &self.ending) {
            self.ending = Some(Ending::Run(index, Some(token)));
        }
    }
}

impl ShmHandler for Launcher {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Launcher {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(Launcher);
delegate_output!(Launcher);
delegate_shm!(Launcher);
delegate_seat!(Launcher);
delegate_keyboard!(Launcher);
delegate_pointer!(Launcher);
delegate_xdg_shell!(Launcher);
delegate_xdg_window!(Launcher);
delegate_activation!(Launcher);
delegate_registry!(Launcher);
