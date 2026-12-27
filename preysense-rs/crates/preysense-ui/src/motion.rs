//! Interruptible, demand-driven one-shot animation engine and slider/UI debouncers.
//!
//! Honors `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`. Exposes
//! `has_active()` / `next_deadline()` so the Win32 message loop schedules ZERO
//! timers or frames when no animations or debounces are active.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use crate::theme::Rgba;

/// Shared motion durations from `DESIGN.md` and `Motion.cs`.
pub const DURATION_PRESS: Duration = Duration::from_millis(85);
pub const DURATION_HOVER: Duration = Duration::from_millis(120);
pub const DURATION_SELECTION: Duration = Duration::from_millis(150);
pub const DURATION_POPUP: Duration = Duration::from_millis(150);
pub const DURATION_CONTENT: Duration = Duration::from_millis(165);
pub const DURATION_WINDOW_ENTER: Duration = Duration::from_millis(185);
pub const DURATION_WINDOW_EXIT: Duration = Duration::from_millis(120);

/// Default commit delay for user slider adjustments (`SliderDebounce.DelayMilliseconds`).
pub const SLIDER_DEBOUNCE_DELAY: Duration = Duration::from_millis(150);

/// Cubic easing curves matching WPF `CubicEase` in `Motion.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
}

impl Easing {
    /// Evaluates easing curve for normalized progress `t` in `[0.0, 1.0]`.
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t * t,
            Self::EaseOut => {
                let u = 1.0 - t;
                1.0 - u * u * u
            }
            Self::EaseInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    let u = -2.0 * t + 2.0;
                    1.0 - (u * u * u) * 0.5
                }
            }
        }
    }
}

/// Property identifier for single-owner animation tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimatedProperty {
    Background,
    Outline,
    Opacity,
    TranslateX,
    TranslateY,
    Scale,
    Angle,
    Height,
    SelectionUnderline,
}

/// Unique owner key ensuring at most one active animation per `(node_id, property)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackKey {
    pub node_id: u64,
    pub property: AnimatedProperty,
}

impl TrackKey {
    pub const fn new(node_id: u64, property: AnimatedProperty) -> Self {
        Self { node_id, property }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnimatedValue {
    Float(f32),
    Color(Rgba),
}

#[derive(Debug, Clone, Copy)]
struct AnimationTrack {
    from: AnimatedValue,
    to: AnimatedValue,
    start: Instant,
    duration: Duration,
    easing: Easing,
    generation: u64,
    current: AnimatedValue,
}

impl AnimationTrack {
    fn sample(&self, now: Instant) -> (AnimatedValue, bool) {
        if self.duration.is_zero() || now <= self.start {
            if self.duration.is_zero() {
                return (self.to, true);
            }
            return (self.from, false);
        }
        let elapsed = now.saturating_duration_since(self.start);
        if elapsed >= self.duration {
            return (self.to, true);
        }
        let raw_t = (elapsed.as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0);
        let eased = self.easing.apply(raw_t);
        let val = match (self.from, self.to) {
            (AnimatedValue::Float(a), AnimatedValue::Float(b)) => {
                AnimatedValue::Float(a + (b - a) * eased)
            }
            (AnimatedValue::Color(a), AnimatedValue::Color(b)) => {
                AnimatedValue::Color(Rgba::lerp_transition(a, b, eased))
            }
            (_, target) => target,
        };
        (val, false)
    }
}

/// Update produced when `MotionEngine::tick` advances or completes a track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationUpdate {
    pub key: TrackKey,
    pub value: AnimatedValue,
    pub completed: bool,
    pub generation: u64,
}

/// Queries Windows `SPI_GETCLIENTAREAANIMATION`.
pub fn client_area_animations_enabled() -> bool {
    let mut enabled: i32 = 1;
    // SAFETY: `enabled` is a valid mutable stack BOOL receiving the query result.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut i32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    };
    if ok { enabled != 0 } else { true }
}

/// Demand-driven, single-owner animation scheduler with zero idle overhead.
#[derive(Debug)]
pub struct MotionEngine {
    tracks: HashMap<TrackKey, AnimationTrack>,
    next_generation: u64,
    animations_allowed: bool,
    suspended_for_theme: bool,
}

impl Default for MotionEngine {
    fn default() -> Self {
        Self::new(client_area_animations_enabled())
    }
}

impl MotionEngine {
    pub fn new(animations_allowed: bool) -> Self {
        Self {
            tracks: HashMap::new(),
            next_generation: 1,
            animations_allowed,
            suspended_for_theme: false,
        }
    }

    pub fn set_animations_allowed(&mut self, allowed: bool) {
        self.animations_allowed = allowed;
        if !allowed {
            self.tracks.clear();
        }
    }

    pub fn animations_allowed(&self) -> bool {
        self.animations_allowed
    }

    /// Suspends brush transitions during a live theme swap (matching `Motion.cs`).
    pub fn set_suspended_for_theme_change(&mut self, suspended: bool) {
        self.suspended_for_theme = suspended;
        if suspended {
            self.tracks.retain(|k, _| {
                !matches!(
                    k.property,
                    AnimatedProperty::Background | AnimatedProperty::Outline
                )
            });
        }
    }

    pub fn has_active(&self) -> bool {
        !self.tracks.is_empty()
    }

    pub fn active_count(&self) -> usize {
        self.tracks.len()
    }

    /// Next frame wakeup hint; returns `None` when idle so ZERO timers run.
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        if self.tracks.is_empty() {
            return None;
        }
        let mut earliest_end: Option<Instant> = None;
        for track in self.tracks.values() {
            let end = track.start + track.duration;
            earliest_end = Some(match earliest_end {
                Some(prev) => prev.min(end),
                None => end,
            });
        }
        let frame_step = now + Duration::from_millis(16);
        earliest_end.map(|end| end.min(frame_step))
    }

    /// Starts or interrupts a float transition, restarting smoothly from the
    /// currently displayed value if already animating.
    pub fn start_float(
        &mut self,
        key: TrackKey,
        from_fallback: f32,
        to: f32,
        duration: Duration,
        easing: Easing,
        now: Instant,
    ) -> AnimationUpdate {
        let start_val = match self.tracks.get(&key).map(|t| t.current) {
            Some(AnimatedValue::Float(cur)) => cur,
            _ => from_fallback,
        };
        let generation = self.bump_generation();

        if !self.animations_allowed || duration.is_zero() || (start_val - to).abs() < 0.0005 {
            self.tracks.remove(&key);
            return AnimationUpdate {
                key,
                value: AnimatedValue::Float(to),
                completed: true,
                generation,
            };
        }

        self.tracks.insert(
            key,
            AnimationTrack {
                from: AnimatedValue::Float(start_val),
                to: AnimatedValue::Float(to),
                start: now,
                duration,
                easing,
                generation,
                current: AnimatedValue::Float(start_val),
            },
        );
        AnimationUpdate {
            key,
            value: AnimatedValue::Float(start_val),
            completed: false,
            generation,
        }
    }

    /// Starts or interrupts a single-owner color transition (baking opacity into alpha
    /// and preserving visible hue across transparent endpoints).
    pub fn start_color(
        &mut self,
        key: TrackKey,
        from_fallback: Rgba,
        to: Rgba,
        duration: Duration,
        easing: Easing,
        now: Instant,
    ) -> AnimationUpdate {
        let start_val = match self.tracks.get(&key).map(|t| t.current) {
            Some(AnimatedValue::Color(cur)) => cur,
            _ => from_fallback,
        };
        let generation = self.bump_generation();

        if !self.animations_allowed
            || self.suspended_for_theme
            || duration.is_zero()
            || start_val == to
        {
            self.tracks.remove(&key);
            return AnimationUpdate {
                key,
                value: AnimatedValue::Color(to),
                completed: true,
                generation,
            };
        }

        self.tracks.insert(
            key,
            AnimationTrack {
                from: AnimatedValue::Color(start_val),
                to: AnimatedValue::Color(to),
                start: now,
                duration,
                easing,
                generation,
                current: AnimatedValue::Color(start_val),
            },
        );
        AnimationUpdate {
            key,
            value: AnimatedValue::Color(start_val),
            completed: false,
            generation,
        }
    }

    /// Advances all active tracks and removes completed ones.
    pub fn tick(&mut self, now: Instant) -> Vec<AnimationUpdate> {
        if self.tracks.is_empty() {
            return Vec::new();
        }
        let mut updates = Vec::with_capacity(self.tracks.len());
        let mut finished = Vec::new();

        for (&key, track) in self.tracks.iter_mut() {
            let (value, completed) = track.sample(now);
            track.current = value;
            updates.push(AnimationUpdate {
                key,
                value,
                completed,
                generation: track.generation,
            });
            if completed {
                finished.push(key);
            }
        }
        for key in finished {
            self.tracks.remove(&key);
        }
        updates
    }

    /// Reads the current animated float value for `key` if active.
    pub fn current_float(&self, key: TrackKey) -> Option<f32> {
        match self.tracks.get(&key)?.current {
            AnimatedValue::Float(v) => Some(v),
            _ => None,
        }
    }

    /// Reads the current animated color value for `key` if active.
    pub fn current_color(&self, key: TrackKey) -> Option<Rgba> {
        match self.tracks.get(&key)?.current {
            AnimatedValue::Color(c) => Some(c),
            _ => None,
        }
    }

    pub fn cancel_property(&mut self, key: TrackKey) {
        self.tracks.remove(&key);
    }

    pub fn cancel_node(&mut self, node_id: u64) {
        self.tracks.retain(|k, _| k.node_id != node_id);
    }

    pub fn clear_all(&mut self) {
        self.tracks.clear();
    }

    fn bump_generation(&mut self) -> u64 {
        let g = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        g
    }
}

/// Window root-content transition state matching `WindowTransition.cs`.
/// Keeps `opacity == 1.0` during entrance to avoid exposing a bright native clear color.
#[derive(Debug, Clone, Copy)]
pub struct WindowTransitionState {
    pub node_id: u64,
    pub scale: f32,
    pub offset_y: f32,
    pub opacity: f32,
    pub generation: u64,
    pub is_exiting: bool,
}

impl WindowTransitionState {
    pub const HIDDEN_SCALE: f32 = 0.995;
    pub const ENTER_OFFSET_Y: f32 = 4.0;
    pub const EXIT_OFFSET_Y: f32 = 4.0;

    pub const fn identity(node_id: u64) -> Self {
        Self {
            node_id,
            scale: 1.0,
            offset_y: 0.0,
            opacity: 1.0,
            generation: 0,
            is_exiting: false,
        }
    }

    pub fn prepare_enter(&mut self, motion: &mut MotionEngine, scale_content: bool) {
        if !motion.animations_allowed() {
            self.cancel(motion);
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.is_exiting = false;
        self.opacity = 1.0;
        self.scale = if scale_content {
            Self::HIDDEN_SCALE
        } else {
            1.0
        };
        self.offset_y = Self::ENTER_OFFSET_Y;
    }

    pub fn play_enter(&mut self, motion: &mut MotionEngine, now: Instant) {
        if !motion.animations_allowed() {
            self.cancel(motion);
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.is_exiting = false;
        self.opacity = 1.0;
        motion.start_float(
            TrackKey::new(self.node_id, AnimatedProperty::Scale),
            self.scale,
            1.0,
            DURATION_WINDOW_ENTER,
            Easing::EaseOut,
            now,
        );
        motion.start_float(
            TrackKey::new(self.node_id, AnimatedProperty::TranslateY),
            self.offset_y,
            0.0,
            DURATION_WINDOW_ENTER,
            Easing::EaseOut,
            now,
        );
    }

    pub fn play_exit(&mut self, motion: &mut MotionEngine, now: Instant) {
        if !motion.animations_allowed() {
            self.cancel(motion);
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.is_exiting = true;
        motion.start_float(
            TrackKey::new(self.node_id, AnimatedProperty::Opacity),
            self.opacity,
            0.0,
            DURATION_WINDOW_EXIT,
            Easing::EaseIn,
            now,
        );
        motion.start_float(
            TrackKey::new(self.node_id, AnimatedProperty::Scale),
            self.scale,
            Self::HIDDEN_SCALE,
            DURATION_WINDOW_EXIT,
            Easing::EaseIn,
            now,
        );
        motion.start_float(
            TrackKey::new(self.node_id, AnimatedProperty::TranslateY),
            self.offset_y,
            Self::EXIT_OFFSET_Y,
            DURATION_WINDOW_EXIT,
            Easing::EaseIn,
            now,
        );
    }

    pub fn apply_update(&mut self, update: AnimationUpdate) {
        if update.key.node_id != self.node_id {
            return;
        }
        if let AnimatedValue::Float(v) = update.value {
            match update.key.property {
                AnimatedProperty::Scale => self.scale = v,
                AnimatedProperty::TranslateY => self.offset_y = v,
                AnimatedProperty::Opacity => self.opacity = v,
                _ => {}
            }
        }
    }

    pub fn cancel(&mut self, motion: &mut MotionEngine) {
        self.generation = self.generation.wrapping_add(1);
        self.is_exiting = false;
        self.scale = 1.0;
        self.offset_y = 0.0;
        self.opacity = 1.0;
        motion.cancel_node(self.node_id);
    }
}

/// One-shot deadline-based UI debouncer (zero idle threads/timers).
#[derive(Debug, Clone)]
pub struct UiDebouncer {
    delay: Duration,
    deadline: Option<Instant>,
}

impl UiDebouncer {
    pub fn new(delay: Duration) -> Self {
        Self {
            delay,
            deadline: None,
        }
    }

    pub fn arm(&mut self, now: Instant) {
        self.deadline = Some(now + self.delay);
    }

    pub fn cancel(&mut self) {
        self.deadline = None;
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Returns `true` once when the deadline expires, clearing the timer.
    pub fn poll(&mut self, now: Instant) -> bool {
        if let Some(dl) = self.deadline
            && now >= dl
        {
            self.deadline = None;
            return true;
        }
        false
    }
}

/// Draft-vs-commit slider state matching `SliderDebounce.cs` (150ms commit delay).
#[derive(Debug, Clone)]
pub struct SliderDebounceState {
    delay: Duration,
    pending_old: f64,
    pending_new: f64,
    has_pending: bool,
    drag_active: bool,
    deadline: Option<Instant>,
}

impl Default for SliderDebounceState {
    fn default() -> Self {
        Self::new(SLIDER_DEBOUNCE_DELAY)
    }
}

impl SliderDebounceState {
    pub fn new(delay: Duration) -> Self {
        Self {
            delay,
            pending_old: 0.0,
            pending_new: 0.0,
            has_pending: false,
            drag_active: false,
            deadline: None,
        }
    }

    /// Sets drag capture state. While dragging, commit timer waits until release.
    pub fn set_drag_active(&mut self, active: bool) {
        self.drag_active = active;
        if active {
            self.deadline = None;
        }
    }

    pub fn is_drag_active(&self) -> bool {
        self.drag_active
    }

    pub fn has_pending(&self) -> bool {
        self.has_pending
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Queues a user-initiated slider change; draft UI updates immediately by caller.
    pub fn queue(&mut self, old_value: f64, new_value: f64, now: Instant) {
        if !self.has_pending {
            self.pending_old = old_value;
        }
        self.pending_new = new_value;
        self.has_pending = true;
        self.deadline = if self.drag_active {
            None
        } else {
            Some(now + self.delay)
        };
    }

    /// Cancels any pending draft (e.g., programmatic refresh superseded it).
    pub fn cancel(&mut self) {
        self.has_pending = false;
        self.deadline = None;
    }

    /// Immediately flushes any pending change, returning `(old_value, new_value)`.
    pub fn flush(&mut self) -> Option<(f64, f64)> {
        if !self.has_pending {
            return None;
        }
        let pair = (self.pending_old, self.pending_new);
        self.cancel();
        Some(pair)
    }

    /// Polls the debounce deadline; returns `(old, new)` once elapsed.
    pub fn poll(&mut self, now: Instant) -> Option<(f64, f64)> {
        if let Some(dl) = self.deadline
            && now >= dl
        {
            return self.flush();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_engine_reports_no_active_tracks_and_no_deadline() {
        let mut engine = MotionEngine::new(true);
        let t0 = Instant::now();
        assert!(!engine.has_active());
        assert_eq!(engine.next_deadline(t0), None);
        assert!(engine.tick(t0).is_empty());
    }

    #[test]
    fn hover_animation_eases_and_clears_when_complete() {
        let mut engine = MotionEngine::new(true);
        let t0 = Instant::now();
        let key = TrackKey::new(1, AnimatedProperty::Opacity);
        engine.start_float(key, 0.0, 1.0, DURATION_HOVER, Easing::EaseOut, t0);
        assert!(engine.has_active());
        assert!(engine.next_deadline(t0).is_some());

        let mid = engine.tick(t0 + Duration::from_millis(60));
        assert_eq!(mid.len(), 1);
        assert!(!mid[0].completed);
        let AnimatedValue::Float(val) = mid[0].value else {
            panic!("expected float");
        };
        assert!(
            val > 0.5 && val < 1.0,
            "ease-out midpoint should be > 0.5, got {val}"
        );

        let done = engine.tick(t0 + DURATION_HOVER);
        assert_eq!(done.len(), 1);
        assert!(done[0].completed);
        assert_eq!(done[0].value, AnimatedValue::Float(1.0));
        assert!(!engine.has_active());
        assert_eq!(engine.next_deadline(t0 + DURATION_HOVER), None);
    }

    #[test]
    fn single_color_owner_restarts_from_displayed_color_on_interrupt() {
        let mut engine = MotionEngine::new(true);
        let t0 = Instant::now();
        let key = TrackKey::new(42, AnimatedProperty::Background);
        let u1 = engine.start_color(
            key,
            Rgba::from_rgb(0, 0, 0),
            Rgba::from_rgb(200, 0, 0),
            DURATION_HOVER,
            Easing::Linear,
            t0,
        );
        let _ = engine.tick(t0 + Duration::from_millis(60));
        let mid = engine.current_color(key).unwrap();
        assert!(mid.r > 80 && mid.r < 120);

        let u2 = engine.start_color(
            key,
            Rgba::from_rgb(255, 255, 255),
            Rgba::from_rgb(0, 0, 200),
            DURATION_HOVER,
            Easing::Linear,
            t0 + Duration::from_millis(60),
        );
        assert_eq!(engine.active_count(), 1);
        assert_ne!(u1.generation, u2.generation);
        assert_eq!(u2.value, AnimatedValue::Color(mid));
    }

    #[test]
    fn reduced_motion_completes_immediately_without_timer() {
        let mut engine = MotionEngine::new(false);
        let t0 = Instant::now();
        let key = TrackKey::new(7, AnimatedProperty::Scale);
        let u = engine.start_float(key, 0.97, 1.0, DURATION_PRESS, Easing::EaseOut, t0);
        assert!(u.completed);
        assert_eq!(u.value, AnimatedValue::Float(1.0));
        assert!(!engine.has_active());
        assert_eq!(engine.next_deadline(t0), None);
    }

    #[test]
    fn window_transition_keeps_opacity_opaque_on_enter() {
        let mut engine = MotionEngine::new(true);
        let t0 = Instant::now();
        let mut tr = WindowTransitionState::identity(1);
        tr.prepare_enter(&mut engine, true);
        assert_eq!(tr.opacity, 1.0);
        assert_eq!(tr.scale, WindowTransitionState::HIDDEN_SCALE);
        assert_eq!(tr.offset_y, WindowTransitionState::ENTER_OFFSET_Y);

        tr.play_enter(&mut engine, t0);
        assert_eq!(tr.opacity, 1.0);
        for u in engine.tick(t0 + DURATION_WINDOW_ENTER) {
            tr.apply_update(u);
        }
        assert_eq!(tr.scale, 1.0);
        assert_eq!(tr.offset_y, 0.0);
        assert!(!engine.has_active());
    }

    #[test]
    fn slider_debounce_defers_while_dragging_and_flushes_on_release() {
        let mut deb = SliderDebounceState::default();
        let t0 = Instant::now();
        deb.set_drag_active(true);
        deb.queue(45.0, 50.0, t0);
        deb.queue(50.0, 65.0, t0 + Duration::from_millis(50));
        assert!(deb.deadline().is_none());
        assert_eq!(deb.poll(t0 + Duration::from_secs(10)), None);

        deb.set_drag_active(false);
        let flushed = deb.flush();
        assert_eq!(flushed, Some((45.0, 65.0)));
        assert!(!deb.has_pending());
    }

    #[test]
    fn slider_debounce_cancel_drops_superseded_draft() {
        let mut deb = SliderDebounceState::default();
        let t0 = Instant::now();
        deb.queue(10.0, 20.0, t0);
        deb.cancel();
        assert_eq!(deb.poll(t0 + Duration::from_secs(1)), None);
        assert!(!deb.has_pending());
    }
}
