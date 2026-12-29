//! Headless counterparts of WindowTransition, SettingSliderRowResponsiveness,
//! SettingValueRowBinding, SharedUiRegression and HardwareDiagnosticsLayout.

use std::time::{Duration, Instant};

use preysense_ui::controls::{
    Button, CpuPowerLimitSliderRow, InputModalityTracker, ModalShell, NAVIGATION_GESTURE_WINDOW,
    NavigationKey, ScrollViewState, SettingSliderRow, SettingValueRow, WindowFooterSurface,
    WindowTitleBar,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize, PxRect, clamp_rect_to_work_area};
use preysense_ui::layout::{Axis, LayoutConstraints, LayoutKind, LayoutTree, NodeStyle};
use preysense_ui::motion::{
    AnimatedProperty, AnimatedValue, DURATION_SELECTION, DURATION_WINDOW_ENTER,
    DURATION_WINDOW_EXIT, Easing, MotionEngine, SLIDER_DEBOUNCE_DELAY, TrackKey,
    WindowTransitionState,
};
use preysense_ui::renderer::{
    DirectWriteTextCache, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{
    BUILTIN_THEMES, SpacingTokens, ThemeTokens, TypographyTokens, format_live_power_watts,
};

fn tick(engine: &mut MotionEngine, window: &mut WindowTransitionState, now: Instant) {
    for update in engine.tick(now) {
        window.apply_update(update);
    }
}

fn assert_identity(window: &WindowTransitionState) {
    assert_eq!(
        (window.opacity, window.scale, window.offset_y),
        (1.0, 1.0, 0.0)
    );
    assert!(!window.is_exiting);
}

#[test]
fn entry_stays_opaque_with_or_without_scaling_and_cancel_releases_only_this_window() {
    let now = Instant::now();
    for scale in [false, true] {
        let mut engine = MotionEngine::new(true);
        let mut window = WindowTransitionState::identity(1);
        let mut other = WindowTransitionState::identity(2);
        other.play_exit(&mut engine, now);
        window.prepare_enter(&mut engine, scale);
        assert_eq!(window.opacity, 1.0);
        assert_eq!(window.window_alpha, WindowTransitionState::ENTER_START_ALPHA);
        window.play_enter(&mut engine, now);
        tick(&mut engine, &mut window, now + DURATION_WINDOW_ENTER / 3);
        assert_eq!(window.opacity, 1.0);
        assert!(window.offset_y > 0.0 && window.offset_y < WindowTransitionState::ENTER_OFFSET_Y);
        assert_eq!(window.scale < 1.0, scale);
        window.cancel(&mut engine);
        assert_identity(&window);
        let remaining = engine.tick(now + DURATION_WINDOW_ENTER);
        assert!(!remaining.is_empty());
        assert!(remaining.iter().all(|u| u.key.node_id == 2 && u.completed));
        assert!(!engine.has_active());
    }
}

#[test]
fn segment_reversals_continue_from_the_displayed_position_then_release_the_track() {
    let mut engine = MotionEngine::new(true);
    let key = TrackKey::new(17, AnimatedProperty::TranslateX);
    let now = Instant::now();
    let mid = now + DURATION_SELECTION / 2;
    engine.start_float(key, 0.0, 34.0, DURATION_SELECTION, Easing::EaseOut, now);
    engine.tick(mid);
    let x = engine.current_float(key).unwrap();
    assert!(x > 0.5 && x < 33.5);
    let reverse = engine.start_float(key, 34.0, 0.0, DURATION_SELECTION, Easing::EaseOut, mid);
    assert_eq!(reverse.value, AnimatedValue::Float(x));
    let forward = engine.start_float(key, 0.0, 34.0, DURATION_SELECTION, Easing::EaseOut, mid);
    assert_eq!(forward.value, reverse.value);
    let updates = engine.tick(mid + DURATION_SELECTION);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].generation, forward.generation);
    assert_eq!(updates[0].value, AnimatedValue::Float(34.0));
    assert!(updates[0].completed);
    assert_eq!(engine.next_deadline(mid + DURATION_SELECTION), None);
}

#[test]
fn exit_interrupts_entry_without_jumping_and_cancellation_invalidates_pending_hide() {
    let mut engine = MotionEngine::new(true);
    let mut window = WindowTransitionState::identity(4);
    let now = Instant::now();
    window.prepare_enter(&mut engine, true);
    window.play_enter(&mut engine, now);
    let reverse_at = now + DURATION_WINDOW_ENTER / 3;
    tick(&mut engine, &mut window, reverse_at);
    let offset = window.offset_y;
    window.play_exit(&mut engine, reverse_at);
    let exit_generation = window.generation;
    tick(&mut engine, &mut window, reverse_at);
    assert_eq!(window.offset_y, offset);
    tick(
        &mut engine,
        &mut window,
        reverse_at + DURATION_WINDOW_EXIT / 2,
    );
    assert!(window.offset_y > offset && window.opacity < 1.0);
    assert!(window.is_exiting);
    window.cancel(&mut engine);
    assert_ne!(window.generation, exit_generation);
    assert!(engine.tick(reverse_at + DURATION_WINDOW_EXIT).is_empty());
    assert_identity(&window);
}

#[test]
fn reduced_motion_clears_in_flight_tracks_and_leaves_no_hidden_transform() {
    let mut engine = MotionEngine::new(true);
    let mut window = WindowTransitionState::identity(7);
    let now = Instant::now();
    window.play_exit(&mut engine, now);
    tick(&mut engine, &mut window, now + DURATION_WINDOW_EXIT / 2);
    assert!(window.opacity < 1.0);
    engine.set_animations_allowed(false);
    window.prepare_enter(&mut engine, true);
    assert_identity(&window);
    window.play_enter(&mut engine, now);
    assert_identity(&window);
    window.play_exit(&mut engine, now);
    assert_identity(&window);
    assert_eq!(engine.next_deadline(now), None);
}

#[test]
fn captured_power_slider_displays_snapped_draft_until_release_then_accepts_one_watt_steps() {
    let mut row = CpuPowerLimitSliderRow::new("PL1", Some(40), true);
    let slider = &mut row.slider;
    assert!(slider.show_stepper && slider.allow_numeric_input);
    let track = DipRect::new(10.0, 20.0, 275.0, 30.0);
    let now = Instant::now();
    // The 245 DIP rail starts at x=25, with one DIP per watt above 5.
    for (x, watts, thumb) in [
        (-50.0, 5.0, 25.0),
        (400.0, 250.0, 270.0),
        (83.0, 65.0, 85.0),
    ] {
        assert_eq!(slider.drag_to_x(track, x, now), watts);
        assert_eq!(slider.format_display_value(), format!("{watts} W"));
        assert_eq!(slider.thumb_center_x(track), thumb);
        assert_eq!(slider.poll_commit(now + Duration::from_secs(2)), None);
        assert_eq!(slider.committed_value, 40.0);
    }
    assert_eq!(slider.end_drag(), Some(65.0));
    assert_eq!(slider.end_drag(), None);
    assert_eq!(slider.step_by(-1, now, true), Some(64.0));
    assert_eq!(slider.format_display_value(), "64 W");
}

#[test]
fn non_numeric_draft_restarts_debounce_and_only_latest_value_commits() {
    let mut slider = SettingSliderRow::lighting_brightness("Brightness", 10.0);
    slider.zero_value_text = Some("Off".into());
    assert!(!slider.allow_numeric_input);
    let now = Instant::now();
    let later = now + Duration::from_millis(90);
    assert_eq!(slider.step_by(-1, now, false), None);
    assert_eq!(slider.format_display_value(), "5%");
    assert_eq!(slider.step_by(-1, later, false), None);
    assert_eq!(slider.format_display_value(), "Off");
    assert_eq!(slider.poll_commit(now + SLIDER_DEBOUNCE_DELAY), None);
    assert_eq!(slider.committed_value, 10.0);
    assert_eq!(
        slider.poll_commit(later + Duration::from_millis(150)),
        Some(0.0)
    );
    assert_eq!(slider.poll_commit(later + Duration::from_secs(1)), None);
    assert_eq!(slider.step_by(-1, later, true), None);
}

#[test]
fn profile_refresh_cancels_stale_commit_and_preserves_nullable_power_limit() {
    let mut row = CpuPowerLimitSliderRow::new("PL2", None, true);
    assert_eq!(row.display_text(), "—");
    let now = Instant::now();
    for (input, expected, display) in [
        (Some(999), Some(250), "250 W"),
        (Some(0), Some(5), "5 W"),
        (Some(63), Some(63), "63 W"),
        (None, None, "—"),
    ] {
        let direction = if row.slider.draft_value == 250.0 {
            -1
        } else {
            1
        };
        row.slider.step_by(direction, now, false);
        assert!(row.slider.debounce.has_pending());
        row.set_watts(input);
        assert_eq!(row.watts, expected);
        assert_eq!(row.display_text(), display);
        assert_eq!(row.slider.poll_commit(now + SLIDER_DEBOUNCE_DELAY), None);
    }
}

#[test]
fn value_row_power_readings_fit_the_number_box_and_do_not_clamp_factory_values() {
    // SettingValueRow is display-only. Measure its 72 DIP box minus the two
    // 8 DIP insets through DirectWrite, without creating a rendering surface.
    let mut cache = DirectWriteTextCache::new().unwrap();
    let format = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_BODY,
        TextWeight::Medium,
        "fr-FR",
    )
    .with_tabular(true)
    .with_align(TextAlign::Trailing, VerticalAlign::Center);
    let mut row = SettingValueRow {
        title: "Sustained".into(),
        value_text: String::new(),
        unit: "W".into(),
        show_stepper: false,
        state: Default::default(),
        automation_id: "PL1".into(),
    };
    for (watts, expected) in [
        (Some(65.0), "65,0"),
        (Some(312.54), "312,5"),
        (Some(-0.01), "0,0"),
        (None, "—"),
        (Some(f64::NAN), "—"),
    ] {
        let formatted = format_live_power_watts(watts, ',');
        row.value_text = formatted
            .strip_suffix(" W")
            .unwrap_or(&formatted)
            .to_owned();
        assert_eq!(row.value_text, expected);
        let size = cache
            .measure_text(&row.value_text, &format, 56.0, 30.0, None)
            .unwrap();
        assert!(size.width <= 56.0 && size.height <= 30.0);
        assert_eq!(size.line_count, 1);
    }
}

#[test]
fn narrow_diagnostics_labels_trim_on_one_line_without_truncating_the_source() {
    let mut cache = DirectWriteTextCache::new().unwrap();
    let format = TextFormatKey::new(
        TypographyTokens::FONT_FAMILY,
        TypographyTokens::FONT_SIZE_BODY,
        TextWeight::Medium,
        "en-US",
    )
    .with_ellipsis(true);
    let label = "Last collected on battery power with a long localized timestamp";
    let wide = cache
        .measure_text(label, &format, 900.0, 30.0, None)
        .unwrap();
    let narrow = cache
        .measure_text(label, &format, 110.0, 30.0, None)
        .unwrap();
    assert!(wide.width > 110.0 && narrow.width <= 110.0);
    assert_eq!(narrow.line_count, 1);
    assert_eq!(
        cache
            .measure_text(label, &format, 900.0, 30.0, None)
            .unwrap()
            .width,
        wide.width
    );
}

#[test]
fn semantic_focus_track_warning_and_success_colors_survive_theme_switches() {
    for theme in BUILTIN_THEMES {
        let tokens = ThemeTokens::resolve(theme, None, None, false);
        assert_eq!(tokens.control_focused_border, tokens.accent);
        assert_eq!(tokens.control_track_fill, tokens.accent);
        assert_ne!(tokens.control_track, tokens.control_track_fill);
        assert_ne!(tokens.danger, tokens.danger_pressed);
        assert!(
            tokens.warning_text.meets_wcag_aa(tokens.warning_surface),
            "{theme:?}"
        );
        assert!(
            tokens.success_text.meets_wcag_aa(tokens.success_surface),
            "{theme:?}"
        );
        assert!(
            tokens.text_on_accent.meets_wcag_aa(tokens.accent),
            "{theme:?}"
        );
    }
}

#[test]
fn titlebar_owns_the_top_right_close_hit_target_and_footer_adds_no_implicit_action() {
    let title = WindowTitleBar::default();
    assert_eq!(title.close_automation_id, "BtnClose");
    for width in [320.0, 530.0, 960.0] {
        let bar = DipRect::new(8.0, 12.0, width, SpacingTokens::TITLE_BAR_HEIGHT);
        let close = title.close_button_rect(bar);
        assert_eq!(close, DipRect::new(bar.right() - 36.0, bar.y, 36.0, 32.0));
        assert_eq!(title.drag_rect(bar).right(), close.x);
        assert!(!title.hit_test_close(bar, DipPoint::new(close.x - 1.0, close.center_y())));
        assert!(title.hit_test_close(bar, DipPoint::new(close.center_x(), close.center_y())));
        let mut footer = WindowFooterSurface { buttons: vec![] };
        let bounds = DipRect::new(8.0, 400.0, width, WindowFooterSurface::desired_height());
        assert!(footer.action_rects(bounds).is_empty());
        footer.buttons.push(Button::primary("Generate report"));
        let actions = footer.action_rects(bounds);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].center_x(), bounds.center_x());
        assert_eq!(
            actions[0].width,
            width - 2.0 * SpacingTokens::FOOTER_PADDING
        );
    }
}

#[test]
fn diagnostics_scroll_moves_table_rows_but_keeps_refresh_and_report_actions_fixed() {
    let mut tree = LayoutTree::new();
    let root = tree.insert(
        None,
        LayoutKind::Stack {
            axis: Axis::Vertical,
            gap: 0.0,
        },
        NodeStyle::default(),
    );
    let refresh = tree.insert(Some(root), LayoutKind::Leaf, NodeStyle::default());
    let view = tree.insert(
        Some(root),
        LayoutKind::ScrollViewport {
            scroll_y: 0.0,
            content_height: 600.0,
        },
        NodeStyle {
            height: Some(180.0),
            clip_to_bounds: true,
            ..Default::default()
        },
    );
    let table = tree.insert(Some(view), LayoutKind::Leaf, NodeStyle::default());
    let report = tree.insert(Some(root), LayoutKind::Leaf, NodeStyle::default());
    let bounds = DipRect::new(0.0, 0.0, 480.0, 248.0);
    tree.measure(
        root,
        LayoutConstraints::tight(DipSize::new(bounds.width, bounds.height)),
        &mut |id, _| DipSize::new(bounds.width, if id == table { 600.0 } else { 34.0 }),
    );
    tree.arrange(root, bounds);
    let rect = |tree: &LayoutTree, id| tree.get(id).unwrap().arranged_rect;
    let top = rect(&tree, refresh);
    let bottom = rect(&tree, report);
    let table_top = rect(&tree, table).y;
    assert_eq!(top.bottom(), table_top);
    assert_eq!(bottom.bottom(), bounds.bottom());
    tree.set_scroll_y(view, 100.0);
    tree.arrange(root, bounds);
    assert_eq!(rect(&tree, table).y, table_top - 100.0);
    assert_eq!(rect(&tree, refresh), top);
    assert_eq!(rect(&tree, report), bottom);
    for (action, area) in [(refresh, top), (report, bottom)] {
        assert_eq!(
            tree.hit_test(DipPoint::new(area.center_x(), area.center_y())),
            Some(action)
        );
    }
}

#[test]
fn content_sized_dialog_grows_scrolls_and_shrinks_within_monitor_limits() {
    let mut modal = ModalShell {
        title: "Diagnostics".into(),
        body_height_dip: 70.0,
        footer: WindowFooterSurface {
            buttons: vec![Button::primary("OK")],
        },
    };
    let small = modal.compute_size(270.0, 600.0);
    assert_eq!(small.width, 380.0);
    modal.body_height_dip = 1500.0;
    let large = modal.compute_size(800.0, 600.0);
    assert_eq!(large, DipSize::new(560.0, 600.0));
    let mut scroll = ScrollViewState {
        scroll_y: 0.0,
        viewport_height: large.height - (small.height - 70.0),
        content_height: modal.body_height_dip,
    };
    let track = DipRect::new(10.0, 32.0, 8.0, scroll.viewport_height);
    assert_eq!(scroll.thumb_rect(track).unwrap().y, track.y);
    scroll.scroll_by(5000.0);
    assert_eq!(scroll.scroll_y, scroll.max_scroll());
    assert!((scroll.thumb_rect(track).unwrap().bottom() - track.bottom()).abs() < 0.001);
    modal.body_height_dip = 70.0;
    scroll.content_height = modal.body_height_dip;
    scroll.scroll_by(0.0);
    assert_eq!(scroll.scroll_y, 0.0);
    assert_eq!(scroll.thumb_rect(track), None);
    assert_eq!(modal.compute_size(270.0, 600.0), small);
}

#[test]
fn reopening_preserves_valid_placement_and_recovers_an_offscreen_window() {
    let work = PxRect::new(-1920, 0, 0, 1040);
    let valid = PxRect::new(-960, 200, -460, 800);
    assert_eq!(clamp_rect_to_work_area(valid, work), valid);
    let offscreen = PxRect::new(2000, -100, 2500, 500);
    assert_eq!(
        clamp_rect_to_work_area(offscreen, work),
        PxRect::new(-500, 0, 0, 600)
    );
}

#[test]
fn focus_ring_follows_navigation_gestures_but_never_text_caret_or_pointer_focus() {
    let mut tracker = InputModalityTracker::new();
    let now = Instant::now();
    for key in [
        NavigationKey::Left,
        NavigationKey::Right,
        NavigationKey::Home,
        NavigationKey::End,
    ] {
        assert!(!tracker.on_key_down(key, true, now));
    }
    assert!(tracker.on_key_down(NavigationKey::Tab, true, now));
    assert!(!tracker.on_focus_acquired(now + NAVIGATION_GESTURE_WINDOW));
    assert!(tracker.is_keyboard_navigation_active());
    assert!(tracker.on_focus_acquired(now + NAVIGATION_GESTURE_WINDOW + Duration::from_millis(1)));
    assert!(!tracker.is_keyboard_navigation_active());
    assert!(tracker.on_controller_navigation(now));
    assert!(tracker.on_pointer_down());
    assert!(!tracker.on_focus_acquired(now));
    tracker.on_pointer_up();
    assert!(tracker.on_key_down(NavigationKey::CtrlF, false, now));
    assert!(tracker.reset_for_window_activation());
    assert!(!tracker.is_keyboard_navigation_active());
}

#[test]
fn enter_interrupting_exit_cancels_stale_opacity_fade() {
    let mut motion = MotionEngine::new(true);
    let mut transition = WindowTransitionState::identity(42);
    let t0 = Instant::now();
    transition.play_exit(&mut motion, t0);
    for u in motion.tick(t0 + Duration::from_millis(60)) {
        transition.apply_update(u);
    }
    assert!(transition.is_exiting);
    assert!(transition.opacity < 1.0);

    // Re-entering mid-exit must cancel the exit opacity track so the window stays opaque.
    let t1 = t0 + Duration::from_millis(60);
    transition.play_enter(&mut motion, t1);
    assert!(!transition.is_exiting);
    assert_eq!(transition.opacity, 1.0);
    for step in [30u64, 90, 200] {
        for u in motion.tick(t1 + Duration::from_millis(step)) {
            transition.apply_update(u);
        }
        assert_eq!(transition.opacity, 1.0);
    }
    assert!(!motion.has_active());
}
