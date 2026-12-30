//! Rolling digit-reel (odometer) control for discrete live telemetry readouts.
//!
//! Only changed ASCII digits roll vertically inside the clipped line box using
//! `StrongEaseOut` deceleration and tabular numerals; separators, signs, units,
//! and unchanged digits remain completely stationary. When settled (or when
//! reduced motion is active), drawing collapses to a single `canvas.draw_text`.

use std::fmt::Write;
use std::time::{Duration, Instant};

use crate::controls::StackText;
use crate::dpi::DipRect;
use crate::motion::Easing;
use crate::renderer::{Canvas, RenderError, TextAlign, TextFormatKey};
use crate::theme::Rgba;

/// One-shot roll duration (`240 ms`, matching crisp `< 300 ms` UI transitions).
pub const ODOMETER_DURATION: Duration = Duration::from_millis(240);

/// Subtle right-to-left per-digit stagger when multiple digits change together.
const DIGIT_STAGGER: Duration = Duration::from_millis(14);
const MAX_STAGGER: Duration = Duration::from_millis(56);

#[derive(Debug, Clone)]
struct OdometerSlot {
    prev_text: String,
    cur_text: String,
    direction: f32, // +1.0 increasing (roll up), -1.0 decreasing (roll down)
    started_at: Instant,
    max_duration: Duration,
    active: bool,
}

impl OdometerSlot {
    fn is_live_at(&self, now: Instant) -> bool {
        self.active && now < self.started_at + self.max_duration
    }
}

/// Per-view state for one or more independent odometer text slots.
#[derive(Debug, Clone, Default)]
pub struct OdometerState {
    slots: Vec<(u64, OdometerSlot)>,
    animations_allowed: bool,
}

impl OdometerState {
    pub fn new(animations_allowed: bool) -> Self {
        Self {
            slots: Vec::new(),
            animations_allowed,
        }
    }

    pub fn set_animations_allowed(&mut self, allowed: bool) {
        self.animations_allowed = allowed;
        if !allowed {
            for (_, slot) in &mut self.slots {
                slot.active = false;
            }
        }
    }

    pub fn animations_allowed(&self) -> bool {
        self.animations_allowed
    }

    pub fn clear(&mut self) {
        self.slots.clear();
    }

    /// Updates `slot_id` with the latest formatted string and optional numeric value.
    ///
    /// First observation, unchanged text, unavailable transitions (no numeric value
    /// on either side), or reduced motion snap immediately without arming a roll.
    pub fn update(
        &mut self,
        slot_id: u64,
        next_text: &str,
        numeric_value: Option<f64>,
        now: Instant,
    ) {
        let entry = self.slots.iter_mut().find(|(id, _)| *id == slot_id);
        let Some((_, slot)) = entry else {
            self.slots.push((
                slot_id,
                OdometerSlot {
                    prev_text: next_text.to_owned(),
                    cur_text: next_text.to_owned(),
                    direction: 1.0,
                    started_at: now,
                    max_duration: ODOMETER_DURATION,
                    active: false,
                },
            ));
            return;
        };

        if slot.cur_text == next_text {
            return;
        }

        let prev_num = parse_first_number(&slot.cur_text);
        let next_num = numeric_value
            .filter(|v| v.is_finite())
            .or_else(|| parse_first_number(next_text));
        let can_roll = self.animations_allowed
            && prev_num.is_some()
            && next_num.is_some()
            && has_digit(&slot.cur_text)
            && has_digit(next_text);

        let direction = match (prev_num, next_num) {
            (Some(p), Some(n)) if n < p => -1.0,
            _ => 1.0,
        };

        let mut old_cur = std::mem::take(&mut slot.cur_text);
        slot.prev_text.clear();
        slot.prev_text.push_str(&old_cur);
        old_cur.clear();
        old_cur.push_str(next_text);
        slot.cur_text = old_cur;
        slot.direction = direction;
        slot.started_at = now;
        if can_roll {
            let changed_digits = count_changed_digits(&slot.prev_text, &slot.cur_text);
            let stagger_extra = DIGIT_STAGGER
                .saturating_mul(changed_digits.saturating_sub(1) as u32)
                .min(MAX_STAGGER);
            slot.max_duration = ODOMETER_DURATION + stagger_extra;
            slot.active = changed_digits > 0;
        } else {
            slot.max_duration = ODOMETER_DURATION;
            slot.active = false;
        }
    }

    /// Retires finished tracks; returns `true` when any slot is still animating.
    pub fn tick(&mut self, now: Instant) -> bool {
        let mut any_active = false;
        for (_, slot) in &mut self.slots {
            if slot.active {
                if now >= slot.started_at + slot.max_duration {
                    slot.active = false;
                } else {
                    any_active = true;
                }
            }
        }
        any_active
    }

    pub fn has_active(&self, now: Instant) -> bool {
        self.slots.iter().any(|(_, slot)| slot.is_live_at(now))
    }

    /// Returns the next frame deadline on a deterministic display-matched grid while
    /// any roll is active, or `None` when idle.
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let interval = crate::motion::active_frame_interval();
        let interval_ns = interval.as_nanos().max(1);
        let mut earliest: Option<Instant> = None;
        for (_, slot) in &self.slots {
            if slot.is_live_at(now) {
                let elapsed_ns = now.saturating_duration_since(slot.started_at).as_nanos();
                let next_step = (elapsed_ns / interval_ns).saturating_add(1);
                let grid_offset = Duration::from_nanos(
                    next_step.saturating_mul(interval_ns).min(u64::MAX as u128) as u64,
                );
                let end = slot.started_at + slot.max_duration;
                let due = (slot.started_at + grid_offset).min(end);
                earliest = Some(earliest.map_or(due, |e| e.min(due)));
            }
        }
        earliest
    }

    pub fn is_active(&self, slot_id: u64, now: Instant) -> bool {
        self.slots
            .iter()
            .find(|(id, _)| *id == slot_id)
            .is_some_and(|(_, slot)| slot.is_live_at(now))
    }

    fn slot_snapshot(&self, slot_id: u64, now: Instant) -> Option<(&str, &str, f32, Duration)> {
        let (_, slot) = self.slots.iter().find(|(id, _)| *id == slot_id)?;
        if !slot.is_live_at(now) {
            return None;
        }
        Some((
            &slot.prev_text,
            &slot.cur_text,
            slot.direction,
            now.saturating_duration_since(slot.started_at),
        ))
    }

    /// Draws `text` with per-digit vertical rolls when `slot_id` is actively transitioning,
    /// falling back to a single `canvas.draw_text` when settled.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &self,
        canvas: &mut Canvas<'_>,
        rect: DipRect,
        text: &str,
        fmt: &TextFormatKey,
        color: Rgba,
        slot_id: u64,
        now: Instant,
    ) -> Result<(), RenderError> {
        let Some((prev_text, cur_text, direction, elapsed)) = self.slot_snapshot(slot_id, now)
        else {
            return canvas.draw_text(text, rect, fmt, color, None);
        };
        if cur_text != text {
            return canvas.draw_text(text, rect, fmt, color, None);
        }

        const MAX_STACK_DIGITS: usize = 32;
        let mut prev_digits = [b'0'; MAX_STACK_DIGITS];
        let mut prev_len = 0usize;
        for b in prev_text.bytes().filter(u8::is_ascii_digit) {
            if prev_len < MAX_STACK_DIGITS {
                prev_digits[prev_len] = b;
                prev_len += 1;
            }
        }
        let mut cur_digits = [b'0'; MAX_STACK_DIGITS];
        let mut total_cur = 0usize;
        for b in cur_text.bytes().filter(u8::is_ascii_digit) {
            if total_cur < MAX_STACK_DIGITS {
                cur_digits[total_cur] = b;
                total_cur += 1;
            }
        }
        if total_cur == 0 {
            return canvas.draw_text(text, rect, fmt, color, None);
        }

        let char_fmt = fmt.clone().with_align(TextAlign::Leading, fmt.v_align);
        // Measure full string width using a trailing sentinel so trailing spaces match exactly.
        let pipe_w = canvas
            .measure_text("|", &char_fmt, rect.width.max(400.0), rect.height.max(16.0), None)
            .map(|m| m.width)
            .unwrap_or(0.0);
        let full_w = measure_with_sentinel(canvas, text, &char_fmt, rect, pipe_w);
        if full_w <= 0.0 || full_w > rect.width + 1.0 {
            return canvas.draw_text(text, rect, fmt, color, None);
        }

        let base_x = match fmt.h_align {
            TextAlign::Leading => rect.x,
            TextAlign::Center => rect.x + (rect.width - full_w) * 0.5,
            TextAlign::Trailing => rect.right() - full_w,
        };
        let font_sz = f32::from_bits(fmt.size_dip_bits).max(8.0);
        let line_h = (font_sz * 1.32).min(rect.height).max(font_sz);
        let travel = line_h;
        let clip_rect = DipRect::new(
            rect.x,
            rect.center_y() - line_h * 0.5,
            rect.width,
            line_h,
        );

        let mut changed_flags = [false; MAX_STACK_DIGITS];
        let mut old_chars = [None::<char>; MAX_STACK_DIGITS];

        // Pair digits from right to left so ones/tens/hundreds line up even when digit count changes.
        for i in (0..total_cur).rev() {
            let offset_from_right = total_cur - 1 - i;
            let old_ch = prev_len
                .checked_sub(offset_from_right + 1)
                .map(|pi| prev_digits[pi] as char);
            old_chars[i] = old_ch;
            if old_ch != Some(cur_digits[i] as char) {
                changed_flags[i] = true;
            }
        }
        let mut stagger_rank = [0usize; MAX_STACK_DIGITS];
        let mut changed_seen_from_right = 0usize;
        for i in (0..total_cur).rev() {
            if changed_flags[i] {
                stagger_rank[i] = changed_seen_from_right;
                changed_seen_from_right += 1;
            }
        }

        canvas.push_clip(clip_rect);
        let res = (|| -> Result<(), RenderError> {
            let mut digit_idx = 0usize;
            let mut static_start: Option<usize> = None;
            for (byte_idx, ch) in text.char_indices() {
                if ch.is_ascii_digit() {
                    if let Some(start) = static_start.take() {
                        let x0 =
                            measure_with_sentinel(canvas, &text[..start], &char_fmt, rect, pipe_w);
                        let seg = &text[start..byte_idx];
                        let seg_w = (measure_with_sentinel(
                            canvas,
                            &text[..byte_idx],
                            &char_fmt,
                            rect,
                            pipe_w,
                        ) - x0)
                            .max(1.0);
                        let seg_r = DipRect::new(base_x + x0, rect.y, seg_w + 4.0, rect.height);
                        canvas.draw_text(seg, seg_r, &char_fmt, color, None)?;
                    }

                    let x0 =
                        measure_with_sentinel(canvas, &text[..byte_idx], &char_fmt, rect, pipe_w);
                    let next_byte = byte_idx + ch.len_utf8();
                    let ch_w = (measure_with_sentinel(
                        canvas,
                        &text[..next_byte],
                        &char_fmt,
                        rect,
                        pipe_w,
                    ) - x0)
                        .max(1.0);
                    let cell = DipRect::new(base_x + x0, rect.y, ch_w + 1.0, rect.height);

                    if changed_flags[digit_idx] {
                        let delay = DIGIT_STAGGER
                            .saturating_mul(stagger_rank[digit_idx] as u32)
                            .min(MAX_STAGGER);
                        let raw_t = if elapsed <= delay {
                            0.0
                        } else {
                            ((elapsed - delay).as_secs_f32() / ODOMETER_DURATION.as_secs_f32())
                                .clamp(0.0, 1.0)
                        };
                        let eased = Easing::StrongEaseOut.apply(raw_t);
                        if let Some(old_ch) = old_chars[digit_idx] {
                            let old_fade = (1.0 - eased).powf(0.6);
                            let old_alpha =
                                (old_fade * f32::from(color.a)).round().clamp(0.0, 255.0) as u8;
                            if old_alpha > 1 {
                                let mut old_buf = [0u8; 4];
                                let old_s = old_ch.encode_utf8(&mut old_buf);
                                let old_r = DipRect::new(
                                    cell.x,
                                    cell.y - direction * travel * eased,
                                    cell.width,
                                    cell.height,
                                );
                                canvas.draw_text(
                                    old_s,
                                    old_r,
                                    &char_fmt,
                                    color.with_alpha(old_alpha),
                                    None,
                                )?;
                            }
                        }
                        let new_fade = eased.powf(0.6);
                        let new_alpha =
                            (new_fade * f32::from(color.a)).round().clamp(0.0, 255.0) as u8;
                        if new_alpha > 1 {
                            let new_s = &text[byte_idx..next_byte];
                            let new_r = DipRect::new(
                                cell.x,
                                cell.y + direction * travel * (1.0 - eased),
                                cell.width,
                                cell.height,
                            );
                            canvas.draw_text(
                                new_s,
                                new_r,
                                &char_fmt,
                                color.with_alpha(new_alpha),
                                None,
                            )?;
                        }
                    } else {
                        canvas.draw_text(&text[byte_idx..next_byte], cell, &char_fmt, color, None)?;
                    }
                    digit_idx += 1;
                } else if static_start.is_none() {
                    static_start = Some(byte_idx);
                }
            }
            if let Some(start) = static_start {
                let x0 = measure_with_sentinel(canvas, &text[..start], &char_fmt, rect, pipe_w);
                let seg = &text[start..];
                let seg_w = (full_w - x0).max(1.0);
                let seg_r = DipRect::new(base_x + x0, rect.y, seg_w + 4.0, rect.height);
                canvas.draw_text(seg, seg_r, &char_fmt, color, None)?;
            }
            Ok(())
        })();
        canvas.pop_clip();
        res
    }
}

fn measure_with_sentinel(
    canvas: &mut Canvas<'_>,
    prefix: &str,
    fmt: &TextFormatKey,
    rect: DipRect,
    pipe_w: f32,
) -> f32 {
    if prefix.is_empty() {
        return 0.0;
    }
    if prefix.len() + 1 > 192 {
        return canvas
            .measure_text(
                prefix,
                fmt,
                rect.width.max(400.0) + 64.0,
                rect.height.max(16.0),
                None,
            )
            .map(|m| m.width.max(0.0))
            .unwrap_or(0.0);
    }
    let mut buf = StackText::<192>::new();
    let _ = buf.write_str(prefix);
    let _ = buf.write_char('|');
    canvas
        .measure_text(
            buf.as_str(),
            fmt,
            rect.width.max(400.0) + 64.0,
            rect.height.max(16.0),
            None,
        )
        .map(|m| (m.width - pipe_w).max(0.0))
        .unwrap_or(0.0)
}

fn has_digit(s: &str) -> bool {
    s.bytes().any(|b| b.is_ascii_digit())
}

fn count_changed_digits(prev: &str, cur: &str) -> usize {
    let p: Vec<u8> = prev.bytes().filter(u8::is_ascii_digit).collect();
    let c: Vec<u8> = cur.bytes().filter(u8::is_ascii_digit).collect();
    let mut changed = 0usize;
    for i in 0..c.len() {
        let offset = c.len() - 1 - i;
        let old = p.len().checked_sub(offset + 1).map(|pi| p[pi]);
        if old != Some(c[i]) {
            changed += 1;
        }
    }
    changed
}

fn parse_first_number(s: &str) -> Option<f64> {
    let mut chars = s.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let is_sign = ch == '-' || ch == '+' || ch == '\u{2212}';
        let starts_num = ch.is_ascii_digit()
            || (is_sign && chars.peek().is_some_and(|&(_, next)| next.is_ascii_digit()));
        if !starts_num {
            continue;
        }
        let mut end = start + ch.len_utf8();
        let mut dot_seen = false;
        let mut comma_count = 0usize;
        let mut last_comma_digits = 0usize;
        let mut digits_after_comma = 0usize;
        while let Some(&(idx, c)) = chars.peek() {
            match c {
                '0'..='9' => {
                    end = idx + 1;
                    if comma_count > 0 && !dot_seen {
                        digits_after_comma += 1;
                    }
                    chars.next();
                }
                ',' if chars.clone().nth(1).is_some_and(|(_, n)| n.is_ascii_digit()) => {
                    end = idx + 1;
                    comma_count += 1;
                    last_comma_digits = digits_after_comma;
                    digits_after_comma = 0;
                    chars.next();
                }
                '.' if !dot_seen
                    && chars.clone().nth(1).is_some_and(|(_, n)| n.is_ascii_digit()) =>
                {
                    dot_seen = true;
                    end = idx + 1;
                    chars.next();
                }
                _ => break,
            }
        }
        let _ = last_comma_digits;
        let treat_comma_as_decimal =
            !dot_seen && comma_count == 1 && matches!(digits_after_comma, 1 | 2);
        let mut cleaned = String::with_capacity(end - start);
        for c in s[start..end].chars() {
            match c {
                '\u{2212}' => cleaned.push('-'),
                ',' if treat_comma_as_decimal => cleaned.push('.'),
                ',' => {}
                other => cleaned.push(other),
            }
        }
        return cleaned.parse::<f64>().ok();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odometer_rolls_on_numeric_change_and_snaps_on_first_unavailable_or_reduced_motion() {
        let t0 = Instant::now();
        let mut odom = OdometerState::new(true);

        // First observation snaps.
        odom.update(1, "64°C", Some(64.0), t0);
        assert!(!odom.is_active(1, t0));
        assert_eq!(odom.next_deadline(t0), None);

        // Unchanged text stays idle.
        odom.update(1, "64°C", Some(64.0), t0 + Duration::from_millis(50));
        assert!(!odom.is_active(1, t0 + Duration::from_millis(50)));

        // Increase rolls upward (+1.0).
        let t1 = t0 + Duration::from_millis(100);
        odom.update(1, "65°C", Some(65.0), t1);
        assert!(odom.is_active(1, t1));
        assert_eq!(odom.slot_snapshot(1, t1).unwrap().2, 1.0);
        assert!(odom.next_deadline(t1).is_some());
        assert!(!odom.tick(t1 + ODOMETER_DURATION));
        assert!(!odom.is_active(1, t1 + ODOMETER_DURATION));

        // Multi-digit decrease rolls downward (-1.0) with stagger extra duration.
        let t2 = t1 + Duration::from_millis(500);
        odom.update(1, "42°C", Some(42.0), t2);
        assert!(odom.is_active(1, t2));
        assert_eq!(odom.slot_snapshot(1, t2).unwrap().2, -1.0);
        assert!(odom.is_active(1, t2 + ODOMETER_DURATION));
        assert!(!odom.tick(t2 + ODOMETER_DURATION + DIGIT_STAGGER));

        // Transitioning to unavailable snaps cleanly.
        let t3 = t2 + Duration::from_millis(500);
        odom.update(1, "—", None, t3);
        assert!(!odom.is_active(1, t3));

        // Reduced motion disables rolling immediately.
        odom.set_animations_allowed(false);
        odom.update(1, "50°C", Some(50.0), t3 + Duration::from_millis(10));
        odom.update(1, "55°C", Some(55.0), t3 + Duration::from_millis(20));
        assert!(!odom.is_active(1, t3 + Duration::from_millis(20)));
        assert_eq!(odom.next_deadline(t3 + Duration::from_millis(20)), None);
    }

    #[test]
    fn parses_signed_and_grouped_numbers() {
        assert_eq!(parse_first_number("+12.5 W"), Some(12.5));
        assert_eq!(parse_first_number("-45.3 W"), Some(-45.3));
        assert_eq!(parse_first_number("1,840 RPM"), Some(1840.0));
        assert_eq!(parse_first_number("CPU: 64°C"), Some(64.0));
        assert_eq!(parse_first_number("—"), None);
    }
}
