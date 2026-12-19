//! What is behind each desktop icon's label, so the label takes a color that
//! reads on it: black over a light wallpaper, white over a dark terminal.
//!
//! When a frame redraws something under a label, canoe draws what is under
//! the label's surface there into memory, without the label, and takes its
//! average luminance. It looks at most every [`INTERVAL`], so a video playing
//! behind a label costs little.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use smithay::output::Output;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::RegistrationToken;
use smithay::utils::{Logical, Physical, Rectangle, Transform};

use super::capture::CaptureTarget;
use super::render::Under;
use super::{LockState, State};
use crate::canoe::{self, Shade};

/// The least time between two looks at what is behind the labels.
const INTERVAL: Duration = Duration::from_millis(200);

/// What canoe knows about the backdrops of the desktop icons' labels.
#[derive(Default)]
pub struct LabelBackdrops {
    /// The shade behind each label, by its icon's window.
    shades: HashMap<canoe::WindowId, Shade>,
    /// Outputs where something was redrawn under a label since canoe last
    /// looked.
    stale: Vec<Output>,
    /// When canoe last looked.
    sampled: Option<Instant>,
    /// Looks again once [`INTERVAL`] has passed since then.
    timer: Option<RegistrationToken>,
}

impl LabelBackdrops {
    /// The shade behind the label of `window_id`'s icon, once canoe looked.
    pub fn shade(&self, window_id: canoe::WindowId) -> Option<Shade> {
        self.shades.get(&window_id).copied()
    }
}

impl State {
    /// A frame redrew `damage` (physical) on `output`: look again behind the
    /// labels there, now or once [`INTERVAL`] has passed since the last look.
    pub fn label_backdrops_damaged(
        &mut self,
        output: &Output,
        damage: &[Rectangle<i32, Physical>],
    ) {
        let scale = output.current_scale().fractional_scale();
        let redrawn = |rect: &Rectangle<i32, Logical>| {
            let rect = to_physical(*rect, scale);
            damage.iter().any(|d| d.overlaps(rect))
        };
        let under_label = self
            .desktop_label_rects()
            .iter()
            .any(|(_, on, rect, _)| on == output && redrawn(rect));
        if !under_label {
            return;
        }
        let backdrops = &mut self.label_backdrops;
        if !backdrops.stale.contains(output) {
            backdrops.stale.push(output.clone());
        }
        if backdrops.timer.is_some() {
            return;
        }
        let now = Instant::now();
        let due = backdrops.sampled.map_or(now, |at| at + INTERVAL);
        if due <= now {
            self.sample_label_backdrops();
            return;
        }
        self.label_backdrops.timer = self
            .loop_handle
            .insert_source(Timer::from_deadline(due), |_, _, state| {
                state.label_backdrops.timer = None;
                state.sample_label_backdrops();
                TimeoutAction::Drop
            })
            .ok();
    }

    /// Look behind the labels on the stale outputs, and redraw the desktops
    /// whose labels now take another color.
    fn sample_label_backdrops(&mut self) {
        // While locked, only the lock surface is drawn; look once unlocked.
        if self.lock_state != LockState::Unlocked {
            return;
        }
        let stale = std::mem::take(&mut self.label_backdrops.stale);
        self.label_backdrops.sampled = Some(Instant::now());
        let rects = self.desktop_label_rects();
        let shown = |window_id: &canoe::WindowId| rects.iter().any(|(id, ..)| id == window_id);
        self.label_backdrops.shades.retain(|id, _| shown(id));

        let mut changed: Vec<canoe::OutputId> = Vec::new();
        for (window_id, output, rect, above) in rects.iter().cloned() {
            if !stale.contains(&output) {
                continue;
            }
            let under = if above {
                Under::RaisedIcons
            } else {
                Under::Desktop
            };
            let Some(luminance) = self.backdrop_luminance(&output, rect, under) else {
                continue;
            };
            let previous = self.label_backdrops.shade(window_id);
            let shade = Shade::of(luminance, previous);
            if previous == Some(shade) {
                continue;
            }
            self.label_backdrops.shades.insert(window_id, shade);
            changed.extend(self.managed_output(&output).map(|o| o.id));
        }
        if changed.is_empty() {
            return;
        }
        {
            let context = self.context.borrow();
            for output_id in changed {
                if let Some(output) = context.outputs.get(&output_id) {
                    if let Some(desktop) = output.borrow_mut().desktop_surface.as_mut() {
                        desktop.dirty = true;
                    }
                }
            }
        }
        self.schedule_wm();
    }

    /// The average relative luminance of what is `under` a desktop surface
    /// of `output` in `rect` (logical, from the output's corner).
    fn backdrop_luminance(
        &mut self,
        output: &Output,
        rect: Rectangle<i32, Logical>,
        under: Under,
    ) -> Option<f64> {
        let scale = output.current_scale().fractional_scale();
        let region = to_physical(rect, scale);
        if region.is_empty() {
            return None;
        }
        let target = CaptureTarget::Output {
            output: output.clone(),
            region,
            transform: Transform::Normal,
            cursor: false,
            under: Some(under),
        };
        let pixels = self.render_capture_mem(target, region.size)?;
        // Bytes B, G, R, A, on the opaque clear color.
        let bgra = pixels.as_chunks::<4>().0;
        let total: f64 = bgra
            .iter()
            .map(|&[b, g, r, _]| canoe::luminance(r, g, b))
            .sum();
        Some(total / bgra.len().max(1) as f64)
    }
}

/// `rect` (logical) in the device pixels of an output at `scale`.
fn to_physical(rect: Rectangle<i32, Logical>, scale: f64) -> Rectangle<i32, Physical> {
    rect.to_f64().to_physical(scale).to_i32_round()
}
