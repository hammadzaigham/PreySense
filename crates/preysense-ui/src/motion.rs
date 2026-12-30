//! Interruptible, demand-driven one-shot animation engine and slider/UI debouncers.
//!
//! Honors `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`. Exposes
//! `has_active()` / `next_deadline()` so the Win32 message loop schedules ZERO
//! timers or frames when no animations or debounces are active.

use std::cell::Cell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use preysense_platform::windows::Foundation::Numerics::Matrix3x2;
use preysense_platform::windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use crate::theme::Rgba;

/// Shared motion durations from `DESIGN.md` and `Motion.cs`.
pub const DURATION_PRESS: Duration = Duration::from_millis(85);
pub const DURATION_HOVER: Duration = Duration::from_millis(120);
pub const DURATION_CHECKBOX: Duration = Duration::from_millis(120);
pub const DURATION_TOOLTIP: Duration = Duration::from_millis(125);
pub const DURATION_TOOLTIP_CLOSE: Duration = Duration::from_millis(90);
pub const DURATION_SELECTION: Duration = Duration::from_millis(150);
pub const DURATION_POPUP: Duration = Duration::from_millis(150);
pub const DURATION_POPUP_CLOSE: Duration = Duration::from_millis(100);
pub const DURATION_CONTENT: Duration = Duration::from_millis(165);
pub const DURATION_METER: Duration = Duration::from_millis(220);
pub const DURATION_REVEAL_EXPAND: Duration = DURATION_CONTENT;
pub const DURATION_REVEAL_COLLAPSE: Duration = DURATION_WINDOW_EXIT;
pub const DURATION_WINDOW_ENTER: Duration = Duration::from_millis(150);
/// Fast OS-layered fade-in duration paired with `DURATION_WINDOW_ENTER` so windows
/// reach full legibility immediately while scale/lift settle smoothly.
pub const DURATION_WINDOW_ENTER_ALPHA: Duration = Duration::from_millis(110);
pub const DURATION_WINDOW_EXIT: Duration = Duration::from_millis(120);

/// Subtle button/tile press scale (`DESIGN.md` section 6).
pub const PRESS_SCALE: f32 = 0.97;
/// Subtle dropdown popup entrance vertical offset (DIP).
pub const POPUP_ENTER_OFFSET_Y: f32 = 5.0;
/// Origin-aware dropdown popup entrance starting scale (`0.96 -> 1.0`).
pub const POPUP_ENTER_SCALE: f32 = 0.96;
/// Origin-aware tooltip entrance starting scale (`0.95 -> 1.0`).
pub const TOOLTIP_ENTER_SCALE: f32 = 0.95;
/// Subtle tooltip entrance vertical offset (DIP).
pub const TOOLTIP_ENTER_OFFSET_Y: f32 = 4.0;

/// Fixed 60 Hz animation frame interval (keeps WARP software rendering fast and low-CPU).
pub const MOTION_FRAME_INTERVAL: Duration =
    Duration::from_nanos(1_000_000_000 / crate::dpi::MOTION_FRAME_HZ as u64);

/// Returns the fixed 60 Hz animation refresh rate.
pub const fn active_frame_hz() -> u32 {
    crate::dpi::MOTION_FRAME_HZ
}

/// Returns the fixed 60 Hz animation frame interval (`~16.67 ms`).
pub const fn active_frame_interval() -> Duration {
    MOTION_FRAME_INTERVAL
}

/// Derives a collision-resistant child node ID for composite controls (tabs, grids).
pub const fn control_child_node_id(parent_id: u64, index: usize) -> u64 {
    let mut h = parent_id ^ 0x9E37_79B9_7F4A_7C15;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= (index as u64).wrapping_add(1);
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

/// Builds a 2D affine matrix scaling uniformly around `(anchor_x, anchor_y)`
/// and then translating vertically by `offset_y` (Direct2D row-vector order).
pub const fn anchor_scale_translate_matrix(
    anchor_x: f32,
    anchor_y: f32,
    scale: f32,
    offset_y: f32,
) -> Matrix3x2 {
    Matrix3x2 {
        m11: scale,
        m12: 0.0,
        m21: 0.0,
        m22: scale,
        m31: anchor_x * (1.0 - scale),
        m32: anchor_y * (1.0 - scale) + offset_y,
    }
}

/// Builds a 2D affine matrix rotating clockwise by `angle_degrees` around
/// `(anchor_x, anchor_y)` in Direct2D row-vector order.
pub fn anchor_rotation_matrix(anchor_x: f32, anchor_y: f32, angle_degrees: f32) -> Matrix3x2 {
    let (sin, cos) = angle_degrees.to_radians().sin_cos();
    Matrix3x2 {
        m11: cos,
        m12: sin,
        m21: -sin,
        m22: cos,
        m31: anchor_x - anchor_x * cos + anchor_y * sin,
        m32: anchor_y - anchor_x * sin - anchor_y * cos,
    }
}

/// Returns `true` when animations should snap immediately because either the
/// app-level reduced-motion preference or Windows `SPI_GETCLIENTAREAANIMATION`
/// disables animation.
pub fn animations_allowed_for(app_reduced_motion: bool) -> bool {
    !app_reduced_motion && client_area_animations_enabled()
}

/// Default commit delay for user slider adjustments (`SliderDebounce.DelayMilliseconds`).
pub const SLIDER_DEBOUNCE_DELAY: Duration = Duration::from_millis(150);

/// Evaluates a 1D cubic Bézier curve `(x1, y1, x2, y2)` at normalized progress `t`.
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let sample_x = |u: f32| {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * x1 + 3.0 * inv * u * u * x2 + u * u * u
    };
    let sample_y = |u: f32| {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * y1 + 3.0 * inv * u * u * y2 + u * u * u
    };
    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    for _ in 0..10 {
        let mid = (lo + hi) * 0.5;
        if sample_x(mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    sample_y((lo + hi) * 0.5)
}

/// Cubic easing curves matching WPF `CubicEase` and crisp UI deceleration curves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    StrongEaseOut,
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
            Self::StrongEaseOut => cubic_bezier(0.23, 1.0, 0.32, 1.0, t),
        }
    }
}

/// Property identifier for single-owner animation tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimatedProperty {
    Background,
    Outline,
    Opacity,
    WindowAlpha,
    TranslateX,
    TranslateY,
    Scale,
    Angle,
    Height,
    SelectionUnderline,
    Progress,
    Radius,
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

/// Live damped-spring state exposed to `RectangularSwitch` for liquid squash & stretch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwitchVisual {
    pub pos: f32,
    pub vel: f32,
    pub target: f32,
    pub press_t: f32,
    pub bg: Option<Rgba>,
}

const SWITCH_SPRING_STIFFNESS: f32 = 1200.0;
const SWITCH_SPRING_DAMPING: f32 = 69.3;
const SWITCH_SPRING_MAX_DT: f32 = 0.35;
const SWITCH_SPRING_SUBSTEP: f32 = 0.004;
const SWITCH_PRESS_IN_RATE: f32 = 1.0 / 0.085;
const SWITCH_PRESS_OUT_RATE: f32 = 1.0 / 0.120;

#[derive(Debug, Clone, Copy)]
struct SwitchSpring {
    pos: f32,
    vel: f32,
    target: f32,
    checked: bool,
    pressed: bool,
    press_t: f32,
    last_at: Instant,
    active: bool,
}

impl SwitchSpring {
    fn step(&mut self, now: Instant) -> bool {
        if !self.active {
            self.last_at = now;
            return false;
        }
        let raw_dt = now.saturating_duration_since(self.last_at).as_secs_f32();
        self.last_at = now;
        let mut remaining = raw_dt.clamp(0.0, SWITCH_SPRING_MAX_DT);
        while remaining > 0.0 {
            let dt = remaining.min(SWITCH_SPRING_SUBSTEP);
            let accel =
                -SWITCH_SPRING_STIFFNESS * (self.pos - self.target) - SWITCH_SPRING_DAMPING * self.vel;
            self.vel += accel * dt;
            self.pos += self.vel * dt;
            remaining -= dt;
        }
        let press_target = if self.pressed { 1.0 } else { 0.0 };
        let press_rate = if self.pressed {
            SWITCH_PRESS_IN_RATE
        } else {
            SWITCH_PRESS_OUT_RATE
        };
        let press_step = press_rate * raw_dt.clamp(0.0, SWITCH_SPRING_MAX_DT);
        if (press_target - self.press_t).abs() <= press_step {
            self.press_t = press_target;
        } else if press_target > self.press_t {
            self.press_t += press_step;
        } else {
            self.press_t -= press_step;
        }

        let pos_done = (self.pos - self.target).abs() < 0.0015 && self.vel.abs() < 0.015;
        let press_done = (self.press_t - press_target).abs() < 0.001;
        if pos_done && press_done {
            self.pos = self.target;
            self.vel = 0.0;
            self.press_t = press_target;
            self.active = false;
        }
        self.active
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ButtonAnimState {
    bg: Rgba,
    pressed: bool,
    disabled: bool,
    overlay: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SliderAnimState {
    hovered: bool,
    pressed: bool,
    disabled: bool,
}

/// Derives a stable FNV-1a node ID for ambient centralized control animation.
pub fn control_anim_id(namespace: u64, automation_id: &str, fallback: (f32, f32, f32, f32)) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64 ^ namespace;
    if !automation_id.is_empty() {
        for &b in automation_id.as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    } else {
        for v in [fallback.0, fallback.1, fallback.2, fallback.3] {
            let bits = v.round() as i32 as u32;
            h ^= u64::from(bits);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    namespace | (h & 0x0FFF_FFFF_FFFF_FFFF)
}

thread_local! {
    static ACTIVE_DRAW_MOTION: Cell<*mut MotionEngine> = const { Cell::new(core::ptr::null_mut()) };
}

/// RAII scope binding a window's centralized `MotionEngine` during synchronous view painting
/// so `Button::draw` and `SettingSliderRow::draw` animate without per-view boilerplate.
#[derive(Debug)]
pub struct DrawMotionGuard(*mut MotionEngine);

impl Drop for DrawMotionGuard {
    fn drop(&mut self) {
        ACTIVE_DRAW_MOTION.with(|slot| slot.set(self.0));
    }
}

/// Binds `motion` as the active draw-time motion engine until the returned guard drops.
pub fn enter_draw_motion_scope(motion: &mut MotionEngine) -> DrawMotionGuard {
    let prev = ACTIVE_DRAW_MOTION.with(|slot| slot.replace(core::ptr::from_mut(motion)));
    DrawMotionGuard(prev)
}

/// Runs `f` with the active window's centralized `MotionEngine`, if one is bound.
pub fn with_draw_motion<R>(f: impl FnOnce(&mut MotionEngine) -> R) -> Option<R> {
    let ptr = ACTIVE_DRAW_MOTION.with(|slot| slot.replace(core::ptr::null_mut()));
    if ptr.is_null() {
        return None;
    }
    struct Restore( *mut MotionEngine );
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE_DRAW_MOTION.with(|slot| slot.set(self.0));
        }
    }
    let _restore = Restore(ptr);
    // SAFETY: `enter_draw_motion_scope` only installs a unique `&mut MotionEngine` for the
    // synchronous extent of a single paint call; clearing the slot prevents nested aliasing.
    Some(f(unsafe { &mut *ptr }))
}

/// Demand-driven, single-owner animation scheduler with zero idle overhead.
#[derive(Debug, Clone)]
pub struct MotionEngine {
    tracks: HashMap<TrackKey, AnimationTrack>,
    switch_springs: HashMap<u64, SwitchSpring>,
    switch_last_bg: HashMap<u64, Rgba>,
    tab_last_selection: HashMap<u64, (usize, f32)>,
    scrollbar_active: HashMap<u64, bool>,
    button_states: HashMap<u64, ButtonAnimState>,
    slider_states: HashMap<u64, SliderAnimState>,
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
            switch_springs: HashMap::new(),
            switch_last_bg: HashMap::new(),
            tab_last_selection: HashMap::new(),
            scrollbar_active: HashMap::new(),
            button_states: HashMap::new(),
            slider_states: HashMap::new(),
            next_generation: 1,
            animations_allowed,
            suspended_for_theme: false,
        }
    }

    pub fn set_animations_allowed(&mut self, allowed: bool) {
        self.animations_allowed = allowed;
        if !allowed {
            self.tracks.clear();
            self.switch_springs.clear();
            self.switch_last_bg.clear();
            self.tab_last_selection.clear();
            self.scrollbar_active.clear();
            self.button_states.clear();
            self.slider_states.clear();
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
            self.button_states.clear();
            self.switch_last_bg.clear();
        }
    }

    pub fn has_active(&self) -> bool {
        !self.tracks.is_empty() || self.switch_springs.values().any(|s| s.active)
    }

    /// Returns `true` when zero animation tracks are active (zero timers needed).
    pub fn is_idle(&self) -> bool {
        self.tracks.is_empty() && !self.switch_springs.values().any(|s| s.active)
    }

    /// Returns `true` when any track belonging to `node_id` is currently active.
    pub fn has_active_for_node(&self, node_id: u64) -> bool {
        self.tracks.keys().any(|k| k.node_id == node_id)
            || self
                .switch_springs
                .get(&node_id)
                .is_some_and(|s| s.active)
    }

    pub fn active_count(&self) -> usize {
        self.tracks.len() + self.switch_springs.values().filter(|s| s.active).count()
    }

    /// Next frame wakeup hint; returns `None` when idle so ZERO timers run.
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let any_spring = self.switch_springs.values().any(|s| s.active);
        if self.tracks.is_empty() && !any_spring {
            return None;
        }
        // Keep all tracks on a single capped 60 Hz grid so WARP software rendering
        // never spins at high refresh rates. A late paint skips missed slots without
        // moving subsequent frames or extending a transition.
        let frame_interval = active_frame_interval();
        let frame_ns = frame_interval.as_nanos().max(1);
        let mut origin = now;
        let mut end = None;
        for track in self.tracks.values() {
            origin = origin.min(track.start);
            let stop = track.start + track.duration;
            end = Some(end.map_or(stop, |at: Instant| at.min(stop)));
        }
        if any_spring {
            let spring_next = now + frame_interval;
            end = Some(end.map_or(spring_next, |at: Instant| at.min(spring_next)));
        }
        let phase = now.duration_since(origin).as_nanos() % frame_ns;
        let next = now + Duration::from_nanos((frame_ns - phase) as u64);
        end.map(|stop| stop.min(next))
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

    /// Advances all active tracks and damped switch springs into `out` (reusing caller storage).
    pub fn tick_into(&mut self, now: Instant, out: &mut Vec<AnimationUpdate>) {
        out.clear();
        if !self.tracks.is_empty() {
            self.tracks.retain(|&key, track| {
                let (value, completed) = track.sample(now);
                track.current = value;
                out.push(AnimationUpdate {
                    key,
                    value,
                    completed,
                    generation: track.generation,
                });
                !completed
            });
        }
        for (&node_id, spring) in &mut self.switch_springs {
            if spring.active {
                let still_active = spring.step(now);
                out.push(AnimationUpdate {
                    key: TrackKey::new(node_id, AnimatedProperty::TranslateX),
                    value: AnimatedValue::Float(spring.pos),
                    completed: !still_active,
                    generation: 0,
                });
            }
        }
    }

    /// Advances all active tracks and damped switch springs, removing completed ones.
    pub fn tick(&mut self, now: Instant) -> Vec<AnimationUpdate> {
        let mut updates = Vec::with_capacity(self.tracks.len());
        self.tick_into(now, &mut updates);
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
        self.switch_springs.remove(&node_id);
        self.switch_last_bg.remove(&node_id);
        self.tab_last_selection.remove(&node_id);
        self.scrollbar_active.remove(&node_id);
        self.button_states.remove(&node_id);
        self.slider_states.remove(&node_id);
    }

    pub fn clear_all(&mut self) {
        self.tracks.clear();
        self.switch_springs.clear();
        self.switch_last_bg.clear();
        self.tab_last_selection.clear();
        self.scrollbar_active.clear();
        self.button_states.clear();
        self.slider_states.clear();
    }

    /// Remembers the previous scrollbar hover/drag state and returns it so collapse
    /// animates cleanly from `1.0 -> 0.0` even after the expand track has settled.
    pub fn update_scrollbar_active(&mut self, node_id: u64, active: bool) -> bool {
        self.scrollbar_active.insert(node_id, active).unwrap_or(false)
    }

    /// Remembers the last sighted target track background color for a switch so
    /// color transitions animate cleanly from rest without caller-side tracking.
    pub fn update_switch_last_bg(&mut self, node_id: u64, to_bg: Rgba) -> Option<Rgba> {
        self.switch_last_bg.insert(node_id, to_bg)
    }

    /// Centralized zero-boilerplate button synchronizer: snaps on first sighting,
    /// animates hover color (`120 ms`) / primary overlay / press scale (`85 ms` to `0.97`)
    /// only when state changes, and settles cleanly to idle.
    pub fn sync_button(
        &mut self,
        node_id: u64,
        bg: Rgba,
        pressed: bool,
        disabled: bool,
        overlay: Option<f32>,
        now: Instant,
    ) -> (Rgba, Option<f32>, f32) {
        let ov_val = overlay.unwrap_or(0.0);
        if disabled || !self.animations_allowed {
            self.cancel_node(node_id);
            return (bg, overlay, 1.0);
        }
        let next = ButtonAnimState {
            bg,
            pressed,
            disabled,
            overlay: ov_val,
        };
        if let Some(prev) = self.button_states.insert(node_id, next) {
            if prev.bg != bg {
                self.trigger_hover_color(node_id, prev.bg, bg, now);
            }
            if prev.pressed != pressed || prev.disabled != disabled {
                self.trigger_press_scale(node_id, pressed, disabled, now);
            }
            if overlay.is_some() && (prev.overlay - ov_val).abs() > 0.01 {
                self.trigger_hover_opacity(node_id, prev.overlay, ov_val, disabled, now);
            }
        }
        let shown_bg = self
            .current_color(TrackKey::new(node_id, AnimatedProperty::Background))
            .unwrap_or(bg);
        let shown_ov = overlay.map(|v| {
            self.current_float(TrackKey::new(node_id, AnimatedProperty::Opacity))
                .unwrap_or(v)
        });
        let scale = self.press_scale(node_id, pressed, disabled);
        (shown_bg, shown_ov, scale)
    }

    /// Centralized zero-boilerplate slider halo synchronizer: snaps on first sighting,
    /// animates thumb hover (`120 ms`) and press/drag halo (`85 ms`), leaving horizontal
    /// drag position 100% immediate.
    pub fn sync_slider(
        &mut self,
        node_id: u64,
        hovered: bool,
        pressed: bool,
        disabled: bool,
        now: Instant,
    ) -> (f32, f32) {
        let hover_rest = if hovered { 1.0 } else { 0.0 };
        let press_rest = if pressed { 1.0 } else { 0.0 };
        if disabled || !self.animations_allowed {
            self.cancel_node(node_id);
            return (0.0, 0.0);
        }
        let next = SliderAnimState {
            hovered,
            pressed,
            disabled,
        };
        if let Some(prev) = self.slider_states.insert(node_id, next) {
            if prev.hovered != hovered {
                self.start_float(
                    TrackKey::new(node_id, AnimatedProperty::Progress),
                    if prev.hovered { 1.0 } else { 0.0 },
                    hover_rest,
                    DURATION_HOVER,
                    Easing::StrongEaseOut,
                    now,
                );
            }
            if prev.pressed != pressed {
                self.start_float(
                    TrackKey::new(node_id, AnimatedProperty::Radius),
                    if prev.pressed { 1.0 } else { 0.0 },
                    press_rest,
                    DURATION_PRESS,
                    Easing::StrongEaseOut,
                    now,
                );
            }
        }
        let h = self
            .current_float(TrackKey::new(node_id, AnimatedProperty::Progress))
            .unwrap_or(hover_rest)
            .clamp(0.0, 1.0);
        let p = self
            .current_float(TrackKey::new(node_id, AnimatedProperty::Radius))
            .unwrap_or(press_rest)
            .clamp(0.0, 1.0);
        (h, p)
    }

    /// Animates button/tile press scale (`85 ms` ease-out to `PRESS_SCALE` / `1.0`).
    /// Disabled controls and reduced motion snap immediately to `1.0`.
    pub fn trigger_press_scale(
        &mut self,
        node_id: u64,
        pressed: bool,
        disabled: bool,
        now: Instant,
    ) -> AnimationUpdate {
        let key = TrackKey::new(node_id, AnimatedProperty::Scale);
        if disabled || !self.animations_allowed {
            self.tracks.remove(&key);
            let generation = self.bump_generation();
            return AnimationUpdate {
                key,
                value: AnimatedValue::Float(1.0),
                completed: true,
                generation,
            };
        }
        let target = if pressed { PRESS_SCALE } else { 1.0 };
        let fallback = if pressed { 1.0 } else { PRESS_SCALE };
        self.start_float(
            key,
            fallback,
            target,
            DURATION_PRESS,
            Easing::StrongEaseOut,
            now,
        )
    }

    /// Reads the current press scale for a button/tile, respecting disabled state
    /// and reduced motion (snaps to `1.0` when disabled or animations disallowed).
    pub fn press_scale(&self, node_id: u64, pressed: bool, disabled: bool) -> f32 {
        if disabled || !self.animations_allowed {
            return 1.0;
        }
        self.current_float(TrackKey::new(node_id, AnimatedProperty::Scale))
            .unwrap_or(if pressed { PRESS_SCALE } else { 1.0 })
    }

    /// Animates hover/state opacity (`120 ms` ease-out).
    pub fn trigger_hover_opacity(
        &mut self,
        node_id: u64,
        from_opacity: f32,
        to_opacity: f32,
        disabled: bool,
        now: Instant,
    ) -> AnimationUpdate {
        let key = TrackKey::new(node_id, AnimatedProperty::Opacity);
        if disabled || !self.animations_allowed {
            self.tracks.remove(&key);
            let generation = self.bump_generation();
            return AnimationUpdate {
                key,
                value: AnimatedValue::Float(to_opacity),
                completed: true,
                generation,
            };
        }
        self.start_float(
            key,
            from_opacity,
            to_opacity,
            DURATION_HOVER,
            Easing::EaseOut,
            now,
        )
    }

    /// Animates hover/state background color (`120 ms` ease-out).
    pub fn trigger_hover_color(
        &mut self,
        node_id: u64,
        from: Rgba,
        to: Rgba,
        now: Instant,
    ) -> AnimationUpdate {
        self.start_color(
            TrackKey::new(node_id, AnimatedProperty::Background),
            from,
            to,
            DURATION_HOVER,
            Easing::EaseOut,
            now,
        )
    }

    /// Centralized momentum-conserving spring synchronizer for boolean/binary switches.
    ///
    /// First sighting snaps cleanly with zero entrance animation. Subsequent changes
    /// to `checked` or `pressed` redirect the live damped spring without resetting velocity.
    pub fn sync_switch(
        &mut self,
        node_id: u64,
        checked: bool,
        pressed: bool,
        disabled: bool,
        bg_override: Option<(Rgba, Rgba)>,
        now: Instant,
    ) {
        if disabled || !self.animations_allowed {
            self.switch_springs.remove(&node_id);
            self.switch_last_bg.remove(&node_id);
            self.tracks
                .remove(&TrackKey::new(node_id, AnimatedProperty::Background));
            return;
        }
        if let Some((from_bg, to_bg)) = bg_override
            && from_bg != to_bg
        {
            self.trigger_hover_color(node_id, from_bg, to_bg, now);
            self.switch_last_bg.insert(node_id, to_bg);
        }
        let target = if checked { 1.0 } else { 0.0 };
        let entry = self.switch_springs.entry(node_id).or_insert(SwitchSpring {
            pos: target,
            vel: 0.0,
            target,
            checked,
            pressed,
            press_t: 0.0,
            last_at: now,
            active: false,
        });
        if entry.checked != checked {
            entry.checked = checked;
            entry.target = target;
            entry.last_at = now;
            entry.active = true;
        }
        if entry.pressed != pressed {
            entry.pressed = pressed;
            entry.last_at = now;
            entry.active = true;
        }
    }

    /// Snaps an idle spring whose `checked` value drifted due to an external/disabled
    /// update so subsequent hover/color updates never replay a stale toggle animation.
    pub fn snap_switch_if_idle(&mut self, node_id: u64, checked: bool, now: Instant) {
        let target = if checked { 1.0 } else { 0.0 };
        if let Some(entry) = self.switch_springs.get_mut(&node_id)
            && !entry.active
            && entry.checked != checked
        {
            entry.pos = target;
            entry.vel = 0.0;
            entry.target = target;
            entry.checked = checked;
            entry.last_at = now;
        }
    }

    /// Reads the live spring state for `node_id` (falling back to the resting state).
    pub fn switch_visual(
        &self,
        node_id: u64,
        checked: bool,
        pressed: bool,
        disabled: bool,
    ) -> SwitchVisual {
        let resting = if checked { 1.0 } else { 0.0 };
        let bg = self.current_color(TrackKey::new(node_id, AnimatedProperty::Background));
        if disabled || !self.animations_allowed {
            return SwitchVisual {
                pos: resting,
                vel: 0.0,
                target: resting,
                press_t: 0.0,
                bg,
            };
        }
        if let Some(spring) = self.switch_springs.get(&node_id)
            && (spring.active || spring.checked == checked)
        {
            SwitchVisual {
                pos: spring.pos,
                vel: spring.vel,
                target: spring.target,
                press_t: spring.press_t,
                bg,
            }
        } else {
            SwitchVisual {
                pos: resting,
                vel: 0.0,
                target: resting,
                press_t: if pressed { 1.0 } else { 0.0 },
                bg,
            }
        }
    }

    /// Animates switch thumb glide via the live damped spring (falling back to a
    /// completed update when animations are disabled).
    pub fn trigger_switch_progress(
        &mut self,
        node_id: u64,
        from_checked: bool,
        to_checked: bool,
        now: Instant,
    ) -> AnimationUpdate {
        let from = if from_checked { 1.0 } else { 0.0 };
        let to = if to_checked { 1.0 } else { 0.0 };
        let key = TrackKey::new(node_id, AnimatedProperty::TranslateX);
        if !self.animations_allowed {
            self.switch_springs.remove(&node_id);
            self.tracks.remove(&key);
            return AnimationUpdate {
                key,
                value: AnimatedValue::Float(to),
                completed: true,
                generation: 0,
            };
        }
        if let Some(existing) = self.switch_springs.get(&node_id)
            && existing.checked == to_checked
            && (existing.target - to).abs() <= 0.001
        {
            if !existing.active && (existing.pos - to).abs() <= 0.001 {
                return AnimationUpdate {
                    key,
                    value: AnimatedValue::Float(existing.pos),
                    completed: true,
                    generation: 0,
                };
            }
            if existing.active {
                return AnimationUpdate {
                    key,
                    value: AnimatedValue::Float(existing.pos),
                    completed: false,
                    generation: 0,
                };
            }
        }
        let no_change = !self.switch_springs.contains_key(&node_id) && from_checked == to_checked;
        let entry = self.switch_springs.entry(node_id).or_insert(SwitchSpring {
            pos: from,
            vel: 0.0,
            target: from,
            checked: from_checked,
            pressed: false,
            press_t: 0.0,
            last_at: now,
            active: false,
        });
        entry.checked = to_checked;
        entry.target = to;
        entry.last_at = now;
        entry.active = !no_change;
        self.tracks.remove(&key);
        AnimationUpdate {
            key,
            value: AnimatedValue::Float(entry.pos),
            completed: no_change,
            generation: 0,
        }
    }

    /// Reads the current normalized switch position (`0.0` off .. `1.0` on).
    pub fn switch_progress(&self, node_id: u64, checked: bool) -> f32 {
        let resting = if checked { 1.0 } else { 0.0 };
        if !self.animations_allowed {
            return resting;
        }
        if let Some(spring) = self.switch_springs.get(&node_id)
            && (spring.active || spring.checked == checked)
        {
            return spring.pos.clamp(0.0, 1.0);
        }
        self.current_float(TrackKey::new(node_id, AnimatedProperty::TranslateX))
            .unwrap_or(resting)
            .clamp(0.0, 1.0)
    }

    /// Returns a liquid-stretching sliding tab/tile underline rect while active.
    pub fn indicator_rect(
        &self,
        node_id: u64,
        y: f32,
        base_w: f32,
        base_h: f32,
    ) -> Option<crate::dpi::DipRect> {
        if !self.animations_allowed {
            return None;
        }
        let track = self
            .tracks
            .get(&TrackKey::new(node_id, AnimatedProperty::SelectionUnderline))?;
        let (AnimatedValue::Float(from), AnimatedValue::Float(to), AnimatedValue::Float(cur)) =
            (track.from, track.to, track.current)
        else {
            return None;
        };
        let dist = (to - from).abs();
        let stretch = if dist > 1.0 {
            let frac = ((cur - from) / (to - from)).clamp(0.0, 1.0);
            let arc = (frac * std::f32::consts::PI).sin();
            0.48 * arc * (dist / 80.0).clamp(0.25, 1.0)
        } else {
            0.0
        };
        let w = base_w * (1.0 + stretch);
        let h = base_h * (1.0 - (stretch * 0.30).min(0.18));
        let cx = cur + base_w * 0.5;
        Some(crate::dpi::DipRect::new(cx - w * 0.5, y + (base_h - h) * 0.5, w, h))
    }

    /// Animates active tab/tile selection indicator slide (`150 ms` ease-out).
    pub fn trigger_indicator_slide(
        &mut self,
        node_id: u64,
        from_x: f32,
        target_x: f32,
        now: Instant,
    ) -> AnimationUpdate {
        self.start_float(
            TrackKey::new(node_id, AnimatedProperty::SelectionUnderline),
            from_x,
            target_x,
            DURATION_SELECTION,
            Easing::StrongEaseOut,
            now,
        )
    }

    /// Centralized zero-boilerplate tab selection indicator synchronizer: snaps on first sighting
    /// and slides smoothly from the live or resting indicator position when `selected_index` changes.
    pub fn sync_tab_selection(
        &mut self,
        node_id: u64,
        selected_index: usize,
        target_x: f32,
        now: Instant,
    ) {
        if !self.animations_allowed {
            self.tab_last_selection.remove(&node_id);
            self.tracks
                .remove(&TrackKey::new(node_id, AnimatedProperty::SelectionUnderline));
            return;
        }
        if let Some((prev_idx, prev_x)) =
            self.tab_last_selection
                .insert(node_id, (selected_index, target_x))
            && prev_idx != selected_index
        {
            let from_x = self.indicator_x(node_id).unwrap_or(prev_x);
            let _ = self.trigger_indicator_slide(node_id, from_x, target_x, now);
        }
    }

    /// Reads the active sliding indicator x-coordinate if an animation is in flight.
    pub fn indicator_x(&self, node_id: u64) -> Option<f32> {
        if !self.animations_allowed {
            return None;
        }
        self.current_float(TrackKey::new(node_id, AnimatedProperty::SelectionUnderline))
    }

    /// Animates dropdown popup open (`150 ms` ease-out) or close (`100 ms` ease-in).
    /// Starts open fades at `0.35` so the popup renders immediately on click frame 0
    /// instead of waiting invisibly for the first timer tick.
    pub fn trigger_popup_open(
        &mut self,
        node_id: u64,
        open: bool,
        now: Instant,
    ) -> AnimationUpdate {
        let (fallback, target, duration, easing) = if open {
            (0.35, 1.0, DURATION_POPUP, Easing::StrongEaseOut)
        } else {
            (1.0, 0.0, DURATION_POPUP_CLOSE, Easing::EaseIn)
        };
        self.start_float(
            TrackKey::new(node_id, AnimatedProperty::Opacity),
            fallback,
            target,
            duration,
            easing,
            now,
        )
    }

    /// Reads current dropdown popup entrance progress (`0.0` closed .. `1.0` open).
    pub fn popup_progress(&self, node_id: u64, open: bool) -> f32 {
        let resting = if open { 1.0 } else { 0.0 };
        if !self.animations_allowed {
            return resting;
        }
        self.current_float(TrackKey::new(node_id, AnimatedProperty::Opacity))
            .unwrap_or(resting)
            .clamp(0.0, 1.0)
    }

    /// Animates collapsible section reveal (`165 ms` ease-out expand, `120 ms` ease-in collapse).
    pub fn trigger_content_reveal(
        &mut self,
        node_id: u64,
        expanded: bool,
        now: Instant,
    ) -> AnimationUpdate {
        let (fallback, target, duration, easing) = if expanded {
            (0.0, 1.0, DURATION_CONTENT, Easing::StrongEaseOut)
        } else {
            (1.0, 0.0, DURATION_WINDOW_EXIT, Easing::EaseIn)
        };
        self.start_float(
            TrackKey::new(node_id, AnimatedProperty::Height),
            fallback,
            target,
            duration,
            easing,
            now,
        )
    }

    /// Reads current collapsible section reveal progress (`0.0` collapsed .. `1.0` expanded).
    pub fn reveal_progress(&self, node_id: u64, expanded: bool) -> f32 {
        let resting = if expanded { 1.0 } else { 0.0 };
        if !self.animations_allowed {
            return resting;
        }
        self.current_float(TrackKey::new(node_id, AnimatedProperty::Height))
            .unwrap_or(resting)
            .clamp(0.0, 1.0)
    }

    /// Reads current chevron rotation angle in degrees synchronized with `reveal_progress`
    /// (e.g. `0.0..=90.0` for `Lucide.ChevronRight`, or `-90.0..=0.0` for `Lucide.ChevronDown`).
    pub fn chevron_angle_deg(
        &self,
        node_id: u64,
        expanded: bool,
        collapsed_deg: f32,
        expanded_deg: f32,
    ) -> f32 {
        let p = self.reveal_progress(node_id, expanded);
        collapsed_deg + (expanded_deg - collapsed_deg) * p
    }

    fn bump_generation(&mut self) -> u64 {
        let g = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        g
    }
}

/// Window root-content transition state matching `WindowTransition.cs`.
/// Keeps D2D `opacity == 1.0` during entrance to avoid exposing a bright native clear color,
/// while driving composited `WS_EX_LAYERED` HWND fade via `window_alpha`.
#[derive(Debug, Clone, Copy)]
pub struct WindowTransitionState {
    pub node_id: u64,
    pub scale: f32,
    pub offset_y: f32,
    pub opacity: f32,
    pub window_alpha: f32,
    pub generation: u64,
    pub is_exiting: bool,
}

impl WindowTransitionState {
    pub const HIDDEN_SCALE: f32 = 0.965;
    /// Subtle entrance scale paired with `StrongEaseOut` for crisp, non-bouncy arrival.
    pub const ENTER_SCALE: f32 = 0.985;
    /// Initial OS-layered alpha on a fresh show (avoids a blank invisible frame 0).
    pub const ENTER_START_ALPHA: f32 = 0.35;
    pub const ENTER_OFFSET_Y: f32 = 6.0;
    pub const EXIT_OFFSET_Y: f32 = 10.0;

    pub const fn identity(node_id: u64) -> Self {
        Self {
            node_id,
            scale: 1.0,
            offset_y: 0.0,
            opacity: 1.0,
            window_alpha: 1.0,
            generation: 0,
            is_exiting: false,
        }
    }

    /// Returns `true` when the transition transform and opacity are at rest.
    pub fn is_identity(&self) -> bool {
        !self.is_exiting
            && (self.scale - 1.0).abs() <= 0.0005
            && self.offset_y.abs() <= 0.05
            && (self.opacity - 1.0).abs() <= 0.001
            && (self.window_alpha - 1.0).abs() <= 0.001
    }

    /// Returns the centered Direct2D transform matrix for this window transition state.
    pub const fn content_transform_matrix(&self, center_x: f32, center_y: f32) -> Matrix3x2 {
        anchor_scale_translate_matrix(center_x, center_y, self.scale, self.offset_y)
    }

    /// Prepares a fast, crisp entrance starting state (`window_alpha` subtly translucent,
    /// D2D content `opacity == 1.0`, gentle upward offset and optional subtle scale).
    /// Snaps immediately to identity when animations are disabled.
    pub fn prepare_enter(&mut self, motion: &mut MotionEngine, scale_content: bool) {
        if !motion.animations_allowed() {
            self.cancel(motion);
            return;
        }
        motion.cancel_node(self.node_id);
        self.generation = self.generation.wrapping_add(1);
        self.is_exiting = false;
        self.opacity = 1.0;
        self.window_alpha = Self::ENTER_START_ALPHA;
        self.scale = if scale_content {
            Self::ENTER_SCALE
        } else {
            1.0
        };
        self.offset_y = Self::ENTER_OFFSET_Y;
    }

    /// Plays a fast, premium entrance (`StrongEaseOut` lift/scale over `165 ms`, faster
    /// `110 ms` composited `window_alpha` fade-in) starting from the current state so
    /// re-showing mid-exit interrupts seamlessly without jumping.
    pub fn play_enter(&mut self, motion: &mut MotionEngine, now: Instant) {
        if !motion.animations_allowed() {
            self.cancel(motion);
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.is_exiting = false;
        self.opacity = 1.0;
        motion.cancel_property(TrackKey::new(self.node_id, AnimatedProperty::Opacity));
        motion.start_float(
            TrackKey::new(self.node_id, AnimatedProperty::WindowAlpha),
            self.window_alpha,
            1.0,
            DURATION_WINDOW_ENTER_ALPHA,
            Easing::StrongEaseOut,
            now,
        );
        if (self.scale - 1.0).abs() > 0.0005 {
            motion.start_float(
                TrackKey::new(self.node_id, AnimatedProperty::Scale),
                self.scale,
                1.0,
                DURATION_WINDOW_ENTER,
                Easing::StrongEaseOut,
                now,
            );
        } else {
            motion.cancel_property(TrackKey::new(self.node_id, AnimatedProperty::Scale));
        }
        motion.start_float(
            TrackKey::new(self.node_id, AnimatedProperty::TranslateY),
            self.offset_y,
            0.0,
            DURATION_WINDOW_ENTER,
            Easing::StrongEaseOut,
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
            TrackKey::new(self.node_id, AnimatedProperty::WindowAlpha),
            self.window_alpha,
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
                AnimatedProperty::WindowAlpha => self.window_alpha = v.clamp(0.0, 1.0),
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
        self.window_alpha = 1.0;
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
    fn late_ticks_keep_the_original_grid_and_final_deadline() {
        let mut motion = MotionEngine::new(true);
        let start = Instant::now();
        motion.trigger_hover_opacity(1, 0.0, 1.0, false, start);
        let first = motion.next_deadline(start).unwrap();
        let period = first - start;
        let late = first + Duration::from_millis(4);
        motion.tick(late);
        assert_eq!(motion.next_deadline(late), Some(first + period));
        assert_eq!(
            motion.next_deadline(start + Duration::from_millis(119)),
            Some(start + DURATION_HOVER)
        );
        motion.tick(start + DURATION_HOVER);
        assert!(motion.next_deadline(start + DURATION_HOVER).is_none());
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
        assert_eq!(tr.window_alpha, WindowTransitionState::ENTER_START_ALPHA);
        assert_eq!(tr.scale, WindowTransitionState::ENTER_SCALE);
        assert_eq!(tr.offset_y, WindowTransitionState::ENTER_OFFSET_Y);

        tr.play_enter(&mut engine, t0);
        assert_eq!(tr.opacity, 1.0);
        assert!(engine.has_active());
        // Alpha settles ahead of transform so content feels immediately legible.
        for u in engine.tick(t0 + DURATION_WINDOW_ENTER_ALPHA) {
            tr.apply_update(u);
        }
        assert_eq!(tr.window_alpha, 1.0);
        assert!(tr.offset_y > 0.0 && tr.offset_y < WindowTransitionState::ENTER_OFFSET_Y);
        assert!(tr.scale > WindowTransitionState::ENTER_SCALE && tr.scale < 1.0);
        for u in engine.tick(t0 + DURATION_WINDOW_ENTER) {
            tr.apply_update(u);
        }
        assert!(tr.is_identity());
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

    #[test]
    fn window_transition_enter_and_exit_timings_are_monotonic_and_match_spec() {
        assert_eq!(WindowTransitionState::HIDDEN_SCALE, 0.965);
        assert_eq!(WindowTransitionState::ENTER_SCALE, 0.985);
        assert_eq!(WindowTransitionState::ENTER_OFFSET_Y, 6.0);
        assert_eq!(WindowTransitionState::EXIT_OFFSET_Y, 10.0);
        assert!(DURATION_WINDOW_ENTER_ALPHA < DURATION_WINDOW_ENTER);
        assert!(DURATION_WINDOW_EXIT < DURATION_WINDOW_ENTER);

        let mut engine = MotionEngine::new(true);
        let mut tr = WindowTransitionState::identity(10);
        let t0 = Instant::now();
        tr.prepare_enter(&mut engine, true);
        tr.play_enter(&mut engine, t0);
        assert!(!tr.is_exiting);
        let mut prev_offset = tr.offset_y;
        let mut prev_scale = tr.scale;
        let mut prev_alpha = tr.window_alpha;
        for ms in [20u64, 55, 110, 150] {
            for u in engine.tick(t0 + Duration::from_millis(ms)) {
                tr.apply_update(u);
            }
            assert_eq!(tr.opacity, 1.0);
            assert!(tr.offset_y <= prev_offset);
            assert!(tr.scale >= prev_scale);
            assert!(tr.window_alpha >= prev_alpha);
            prev_offset = tr.offset_y;
            prev_scale = tr.scale;
            prev_alpha = tr.window_alpha;
        }
        assert!(tr.is_identity());
        assert!(engine.is_idle());
        assert_eq!(engine.next_deadline(t0 + DURATION_WINDOW_ENTER), None);

        // Exit animates monotonically over 120ms ease-in.
        let te = t0 + Duration::from_millis(200);
        tr.play_exit(&mut engine, te);
        assert!(tr.is_exiting);
        let mut prev_exit_offset = tr.offset_y;
        let mut prev_exit_scale = tr.scale;
        let mut prev_exit_opacity = tr.opacity;
        let mut prev_exit_alpha = tr.window_alpha;
        for ms in [20u64, 50, 80, 120] {
            for u in engine.tick(te + Duration::from_millis(ms)) {
                tr.apply_update(u);
            }
            assert!(tr.offset_y >= prev_exit_offset);
            assert!(tr.scale <= prev_exit_scale);
            assert!(tr.opacity <= prev_exit_opacity);
            assert!(tr.window_alpha <= prev_exit_alpha);
            prev_exit_offset = tr.offset_y;
            prev_exit_scale = tr.scale;
            prev_exit_opacity = tr.opacity;
            prev_exit_alpha = tr.window_alpha;
        }
        assert_eq!(tr.offset_y, WindowTransitionState::EXIT_OFFSET_Y);
        assert_eq!(tr.scale, WindowTransitionState::HIDDEN_SCALE);
        assert_eq!(tr.opacity, 0.0);
        assert_eq!(tr.window_alpha, 0.0);
        assert!(engine.is_idle());
        assert_eq!(engine.next_deadline(te + DURATION_WINDOW_EXIT), None);

        // Re-entering mid-exit reverses seamlessly from the displayed state without jumping.
        let tr2 = te + Duration::from_millis(200);
        tr.play_exit(&mut engine, tr2);
        for u in engine.tick(tr2 + Duration::from_millis(50)) {
            tr.apply_update(u);
        }
        assert!(tr.is_exiting);
        let mid_alpha = tr.window_alpha;
        let mid_offset = tr.offset_y;
        tr.play_enter(&mut engine, tr2 + Duration::from_millis(50));
        assert!(!tr.is_exiting);
        assert_eq!(tr.window_alpha, mid_alpha);
        assert_eq!(tr.offset_y, mid_offset);
        for u in engine.tick(tr2 + Duration::from_millis(50) + DURATION_WINDOW_ENTER) {
            tr.apply_update(u);
        }
        assert!(tr.is_identity());
        assert!(engine.is_idle());
    }

    #[test]
    fn control_motion_helpers_respect_timings_disabled_reduced_motion_and_idle_invariant() {
        let mut engine = MotionEngine::new(true);
        let t0 = Instant::now();

        // Press scale: 85ms ease-out to 0.97, disabled snaps to 1.0.
        let _ = engine.trigger_press_scale(1, true, false, t0);
        assert!(engine.has_active_for_node(1));
        let _ = engine.tick(t0 + Duration::from_millis(42));
        let mid_scale = engine.press_scale(1, true, false);
        assert!(mid_scale > PRESS_SCALE && mid_scale < 1.0);
        let _ = engine.tick(t0 + DURATION_PRESS);
        assert!((engine.press_scale(1, true, false) - PRESS_SCALE).abs() < 0.0005);
        assert!(engine.is_idle());
        let u_dis = engine.trigger_press_scale(2, true, true, t0);
        assert!(u_dis.completed);
        assert_eq!(u_dis.value, AnimatedValue::Float(1.0));
        assert!(engine.is_idle());

        // Switch thumb glide: critically damped spring (no jitter/overshoot).
        let _ = engine.trigger_switch_progress(3, false, true, t0);
        let _ = engine.tick(t0 + Duration::from_millis(75));
        let sw_mid = engine.switch_progress(3, true);
        assert!(sw_mid > 0.5 && sw_mid < 1.0);
        let _ = engine.tick(t0 + DURATION_SELECTION);
        let sw_150 = engine.switch_progress(3, true);
        assert!(sw_150 > 0.9 && sw_150 <= 1.0);
        let _ = engine.tick(t0 + Duration::from_millis(320));
        assert_eq!(engine.switch_progress(3, true), 1.0);
        assert!(engine.is_idle());

        // Indicator slide: 150ms ease-out.
        let _ = engine.trigger_indicator_slide(4, 10.0, 110.0, t0);
        let _ = engine.tick(t0 + Duration::from_millis(75));
        let ind = engine.indicator_x(4).unwrap();
        assert!(ind > 60.0 && ind < 110.0);
        let _ = engine.tick(t0 + DURATION_SELECTION);
        assert_eq!(engine.indicator_x(4), None);
        assert!(engine.is_idle());

        // Popup open (150ms ease-out) and content reveal (165ms ease-out).
        let _ = engine.trigger_popup_open(5, true, t0);
        let _ = engine.trigger_content_reveal(6, true, t0);
        let _ = engine.tick(t0 + DURATION_POPUP);
        assert_eq!(engine.popup_progress(5, true), 1.0);
        assert!(engine.has_active_for_node(6));
        assert!(engine.reveal_progress(6, true) < 1.0);
        let _ = engine.tick(t0 + DURATION_CONTENT);
        assert_eq!(engine.reveal_progress(6, true), 1.0);
        assert!(engine.is_idle());
        assert_eq!(engine.next_deadline(t0 + DURATION_CONTENT), None);

        // Reduced motion snaps everything immediately without arming tracks.
        engine.set_animations_allowed(false);
        assert!(engine.trigger_press_scale(7, true, false, t0).completed);
        assert_eq!(engine.press_scale(7, true, false), 1.0);
        assert!(engine.trigger_switch_progress(8, false, true, t0).completed);
        assert!(engine.trigger_popup_open(9, true, t0).completed);
        assert!(engine.trigger_content_reveal(10, true, t0).completed);
        assert!(engine.is_idle());
    }

    #[test]
    fn switch_spring_conserves_momentum_and_liquid_indicator_stretches() {
        let t0 = Instant::now();
        let mut engine = MotionEngine::new(true);

        // First sighting snaps without animating.
        engine.sync_switch(42, false, false, false, None, t0);
        assert!(engine.is_idle());

        // Flip ON: spring accelerates rapidly with positive velocity.
        engine.sync_switch(42, true, false, false, None, t0);
        assert!(!engine.is_idle());
        let _ = engine.tick(t0 + Duration::from_millis(28));
        let mid = engine.switch_visual(42, true, false, false);
        assert!(mid.pos > 0.1 && mid.pos < 0.9);
        assert!(mid.vel > 5.0, "expected strong mid-flight velocity, got {}", mid.vel);

        // Mid-flight reversal conserves live velocity and smoothly redirects toward 0.0.
        let t_rev = t0 + Duration::from_millis(28);
        engine.sync_switch(42, false, false, false, None, t_rev);
        let rev0 = engine.switch_visual(42, false, false, false);
        assert!((rev0.vel - mid.vel).abs() < 0.001, "reversal must preserve momentum");

        // Advance in 16 ms frames until settled.
        let mut t = t_rev;
        for _ in 0..40 {
            t += Duration::from_millis(16);
            let _ = engine.tick(t);
            if engine.is_idle() {
                break;
            }
        }
        assert!(engine.is_idle(), "spring should settle cleanly to idle");
        let end = engine.switch_visual(42, false, false, false);
        assert_eq!(end.pos, 0.0);
        assert_eq!(end.vel, 0.0);

        // Liquid indicator stretches wider mid-slide than base width.
        let _ = engine.trigger_indicator_slide(99, 10.0, 130.0, t);
        let _ = engine.tick(t + Duration::from_millis(45));
        let rect = engine.indicator_rect(99, 30.0, 22.0, 3.0).expect("active indicator");
        assert!(rect.width > 22.0, "indicator should stretch mid-slide");
        assert!(rect.height < 3.0, "indicator should squash slightly mid-slide");
    }

    #[test]
    fn animation_cadence_is_capped_at_60_hz() {
        assert_eq!(active_frame_hz(), 60);
        assert_eq!(active_frame_interval(), Duration::from_nanos(1_000_000_000 / 60));
        let mut engine = MotionEngine::new(true);
        let t0 = Instant::now();
        engine.trigger_hover_opacity(50, 0.0, 1.0, false, t0);
        let dl = engine.next_deadline(t0).unwrap();
        assert!(dl - t0 >= Duration::from_millis(16));
    }

    #[test]
    fn ambient_button_and_slider_sync_snap_first_animate_changes_and_settle_idle() {
        let mut motion = MotionEngine::new(true);
        let t0 = Instant::now();
        let btn_id = control_anim_id(0xA000_0000_0000_0000, "Btn.Test", (0.0, 0.0, 80.0, 32.0));
        let sl_id = control_anim_id(0xB000_0000_0000_0000, "Slider.Test", (0.0, 0.0, 200.0, 30.0));

        {
            let _guard = enter_draw_motion_scope(&mut motion);
            let res = with_draw_motion(|m| {
                let (bg, _, scale) =
                    m.sync_button(btn_id, Rgba::from_rgb(20, 20, 20), false, false, Some(0.0), t0);
                assert_eq!(bg, Rgba::from_rgb(20, 20, 20));
                assert_eq!(scale, 1.0);
                assert!(m.is_idle(), "first sighting must snap");

                // Hover + press triggers animated tracks cleanly.
                let (_, _, _) =
                    m.sync_button(btn_id, Rgba::from_rgb(60, 60, 60), true, false, Some(1.0), t0);
                assert!(m.has_active_for_node(btn_id));

                // Slider snaps on first sighting, then animates on hover/press.
                assert_eq!(m.sync_slider(sl_id, false, false, false, t0), (0.0, 0.0));
                let _ = m.sync_slider(sl_id, true, true, false, t0);
                assert!(m.has_active_for_node(sl_id));
            });
            assert!(res.is_some());
        }
        assert!(with_draw_motion(|_| ()).is_none(), "guard must restore null scope");

        let _ = motion.tick(t0 + Duration::from_millis(45));
        let mid_scale = motion.press_scale(btn_id, true, false);
        assert!(mid_scale > PRESS_SCALE && mid_scale < 1.0);

        let _ = motion.tick(t0 + DURATION_HOVER);
        assert!(motion.is_idle());

        // Disabled cancels and snaps immediately.
        let (_, _, sc_dis) =
            motion.sync_button(btn_id, Rgba::from_rgb(20, 20, 20), true, true, None, t0);
        assert_eq!(sc_dis, 1.0);
        assert_eq!(motion.sync_slider(sl_id, true, true, true, t0), (0.0, 0.0));
        assert!(motion.is_idle());
    }

    #[test]
    fn switch_visual_ignores_stale_inactive_spring_after_checked_change() {
        let mut engine = MotionEngine::new(true);
        let t0 = Instant::now();
        engine.sync_switch(99, false, false, false, None, t0);
        assert_eq!(engine.switch_visual(99, false, false, false).pos, 0.0);
        assert_eq!(engine.switch_progress(99, false), 0.0);
        assert_eq!(engine.switch_visual(99, true, false, false).pos, 1.0);
        assert_eq!(engine.switch_progress(99, true), 1.0);
        engine.trigger_switch_progress(99, false, true, t0);
        assert!(engine.switch_visual(99, true, false, false).pos < 0.5);
    }

    #[test]
    fn redundant_trigger_switch_progress_does_not_reactivate_settled_switch() {
        let mut engine = MotionEngine::new(true);
        let t0 = Instant::now();
        let upd = engine.trigger_switch_progress(101, false, true, t0);
        assert!(!upd.completed);
        let mut t = t0;
        for _ in 0..40 {
            t += Duration::from_millis(16);
            let _ = engine.tick(t);
            if engine.is_idle() {
                break;
            }
        }
        assert!(engine.is_idle());
        let repeat = engine.trigger_switch_progress(101, false, true, t + Duration::from_millis(50));
        assert!(repeat.completed);
        assert!(engine.is_idle());
    }
}
