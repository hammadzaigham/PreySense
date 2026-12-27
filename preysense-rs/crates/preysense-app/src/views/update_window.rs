//! `Update.Window` native view (`Width=480`, `SizeToContent="Height"`, `ShowInTaskbar=true`)
//! matching `UpdateWindow.xaml` and Worker E2 requirements:
//! - Version header (`current -> new`, size, date).
//! - Status & progress bar card.
//! - Release notes rendered from `markdown_notes::parse_release_notes` blocks
//!   (clickable HTTPS links ONLY; non-HTTPS / `javascript:` dropped completely).
//! - Check / Download / Install / Skip / Later / Retry / Cancel actions.

use preysense_core::updater::UpdateState;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, ScrollViewState, ThemedIcon, WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextWeight, VerticalAlign,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::markdown_notes::{MarkdownBlock, MarkdownInline, parse_release_notes};
use crate::update_policy::{RELEASES_URL, UpdateReleaseInfo, is_trusted_github_url};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_scrollbar_if_needed,
    draw_section_header, draw_title_bar, draw_wrapped_text, estimate_wrapped_lines,
    footer_rect_for_window, title_bar_close_record, vk,
};

#[derive(Debug, Clone)]
pub struct UpdateLinkTarget {
    pub label: String,
    pub url: String,
    pub rect: DipRect,
}

#[derive(Debug, Clone)]
pub struct UpdateSnapshot {
    pub state: UpdateState,
    pub current_version: String,
    pub release: Option<UpdateReleaseInfo>,
    pub bytes_received: u64,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: f64,
    pub eta_seconds: Option<u64>,
    pub error_message: Option<String>,
}

impl Default for UpdateSnapshot {
    fn default() -> Self {
        Self {
            state: UpdateState::Idle,
            current_version: preysense_defs::APP_VERSION.to_string(),
            release: None,
            bytes_received: 0,
            total_bytes: None,
            speed_bytes_per_sec: 0.0,
            eta_seconds: None,
            error_message: None,
        }
    }
}

#[derive(Debug)]
struct UpdateLayout {
    scroll_viewport: DipRect,
    content_height: f32,
    footer_rect: Option<DipRect>,
    status_card: DipRect,
    status_icon: &'static str,
    status_title: &'static str,
    status_detail: Option<(DipRect, String)>,
    meta_rect: Option<DipRect>,
    notes_card: Option<DipRect>,
    notes_header: DipRect,
    view_full_btn: DipRect,
    notes_body: DipRect,
    link_rects: Vec<UpdateLinkTarget>,
    progress_card: Option<DipRect>,
    progress_bar_rect: DipRect,
    secondary_rect: Option<DipRect>,
    skip_rect: Option<DipRect>,
    primary_rect: Option<DipRect>,
}

#[derive(Debug)]
pub struct UpdateWindowView {
    pub snapshot: UpdateSnapshot,
    parsed_blocks: Vec<MarkdownBlock>,
    scroll: ScrollViewState,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
}

impl Default for UpdateWindowView {
    fn default() -> Self {
        Self::new(UpdateSnapshot::default())
    }
}

impl UpdateWindowView {
    pub fn new(snapshot: UpdateSnapshot) -> Self {
        let parsed_blocks = snapshot
            .release
            .as_ref()
            .map(|r| parse_release_notes(Some(&r.release_notes)))
            .unwrap_or_default();
        Self {
            snapshot,
            parsed_blocks,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
        }
    }

    pub fn set_snapshot(&mut self, snapshot: UpdateSnapshot) {
        self.parsed_blocks = snapshot
            .release
            .as_ref()
            .map(|r| parse_release_notes(Some(&r.release_notes)))
            .unwrap_or_default();
        self.snapshot = snapshot;
    }

    /// Returns all safe clickable HTTPS links extracted from the parsed release notes.
    pub fn safe_links(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for block in &self.parsed_blocks {
            match block {
                MarkdownBlock::Heading { inlines, .. }
                | MarkdownBlock::Paragraph { inlines, .. } => {
                    collect_https_links(inlines, &mut out)
                }
                MarkdownBlock::BulletList(items) | MarkdownBlock::NumberedList(items) => {
                    for it in items {
                        collect_https_links(it, &mut out);
                    }
                }
                MarkdownBlock::Table { headers, rows } => {
                    for h in headers {
                        collect_https_links(h, &mut out);
                    }
                    for r in rows {
                        for c in r {
                            collect_https_links(c, &mut out);
                        }
                    }
                }
            }
        }
        out
    }

    pub fn parsed_blocks(&self) -> &[MarkdownBlock] {
        &self.parsed_blocks
    }

    fn state_for(&self, id: &str, enabled: bool) -> InteractionState {
        InteractionState {
            hovered: self.hovered_id.as_deref() == Some(id),
            pressed: self.pressed_id.as_deref() == Some(id),
            disabled: !enabled,
            keyboard_focused: false,
        }
    }

    fn format_bytes(bytes: u64) -> String {
        if bytes >= 1024 * 1024 {
            format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
        } else if bytes >= 1024 {
            format!("{:.0} KB", bytes as f64 / 1024.0)
        } else {
            format!("{bytes} B")
        }
    }

    fn download_total(&self) -> Option<u64> {
        self.snapshot
            .total_bytes
            .filter(|&total| self.snapshot.state == UpdateState::Downloading && total > 0)
    }

    fn status_copy(&self, ctx: &ViewContext) -> (&'static str, &'static str, String) {
        match self.snapshot.state {
            UpdateState::Idle | UpdateState::Checking => (
                "Lucide.RefreshCw",
                ctx.tr(StringKey::Update_Checking),
                String::new(),
            ),
            UpdateState::UpToDate => (
                "Lucide.Check",
                ctx.tr(StringKey::Update_Up_To_Date),
                self.snapshot.current_version.clone(),
            ),
            UpdateState::UpdateAvailable => (
                "Lucide.Download",
                ctx.tr(StringKey::Update_Available),
                String::new(),
            ),
            UpdateState::Downloading => (
                "Lucide.Download",
                ctx.tr(StringKey::Update_Downloading),
                self.snapshot
                    .release
                    .as_ref()
                    .map(|r| r.asset_name.clone())
                    .unwrap_or_else(|| "PreySense.exe".to_string()),
            ),
            UpdateState::Verifying => (
                "Lucide.ShieldCheck",
                ctx.tr(StringKey::Update_Verifying),
                ctx.tr(StringKey::Update_Verifying_Subtitle).to_string(),
            ),
            UpdateState::ReadyToInstall | UpdateState::Installing => (
                "Lucide.Check",
                ctx.tr(StringKey::Update_Ready),
                ctx.tr(StringKey::Update_Ready_Subtitle).to_string(),
            ),
            UpdateState::Cancelled => (
                "Lucide.X",
                ctx.tr(StringKey::Update_Cancelled),
                ctx.tr(StringKey::Update_Cancelled_Subtitle).to_string(),
            ),
            UpdateState::Failed => (
                "Lucide.TriangleAlert",
                ctx.tr(StringKey::Update_Failed),
                self.snapshot
                    .error_message
                    .clone()
                    .unwrap_or_else(|| ctx.tr(StringKey::Update_Error_Generic).to_string()),
            ),
        }
    }

    fn footer_labels(&self, ctx: &ViewContext) -> (Option<String>, Option<String>, Option<String>) {
        // (secondary, skip, primary)
        match self.snapshot.state {
            UpdateState::Idle | UpdateState::Checking | UpdateState::Downloading => {
                (Some(ctx.tr(StringKey::Cancel).to_string()), None, None)
            }
            UpdateState::UpToDate => (
                None,
                None,
                Some(ctx.tr(StringKey::Update_Check_Again).to_string()),
            ),
            UpdateState::UpdateAvailable => (
                Some(ctx.tr(StringKey::Later).to_string()),
                Some("Skip".to_string()),
                Some(ctx.tr(StringKey::Update_Now).to_string()),
            ),
            UpdateState::Verifying | UpdateState::Installing => (None, None, None),
            UpdateState::ReadyToInstall => (
                Some(ctx.tr(StringKey::Later).to_string()),
                None,
                Some(ctx.tr(StringKey::Update_Restart_Install).to_string()),
            ),
            UpdateState::Cancelled | UpdateState::Failed => {
                (None, None, Some(ctx.tr(StringKey::Retry).to_string()))
            }
        }
    }

    fn compute_layout(
        &self,
        ctx: &ViewContext,
        max_work_height_dip: f32,
    ) -> (DipSize, UpdateLayout) {
        let win_w = ctx.spec.width_dip as f32;
        let pad_x = 14.0_f32;
        let card_w = win_w - pad_x * 2.0;
        let cp = SpacingTokens::CARD_PADDING;
        let inner_w = card_w - cp * 2.0;

        let show_meta = self.snapshot.release.is_some();
        let show_notes = self.snapshot.release.is_some()
            && matches!(
                self.snapshot.state,
                UpdateState::UpdateAvailable
                    | UpdateState::Downloading
                    | UpdateState::Verifying
                    | UpdateState::ReadyToInstall
            );
        let show_progress = matches!(
            self.snapshot.state,
            UpdateState::Checking | UpdateState::Downloading | UpdateState::Verifying
        );

        let (status_icon, status_title, detail) = self.status_copy(ctx);
        let status_w = inner_w - 30.0;
        let detail_h = if detail.is_empty() {
            0.0
        } else {
            estimate_wrapped_lines(&detail, status_w, 7.2) as f32 * 20.0
        };
        let status_h = cp * 2.0 + 22.0 + detail_h + if show_meta { 22.0 } else { 0.0 };
        let notes_text = render_blocks_text(&self.parsed_blocks);
        let notes_text_h = if notes_text.trim().is_empty() {
            0.0
        } else {
            estimate_wrapped_lines(&notes_text, inner_w, 6.8) as f32 * 18.0
        };
        let links = self.safe_links();
        let links_h = if links.is_empty() {
            0.0
        } else {
            24.0 * links.len() as f32
        };
        let notes_h = if show_notes {
            cp * 2.0
                + 22.0
                + if notes_text_h > 0.0 {
                    6.0 + notes_text_h
                } else {
                    0.0
                }
                + links_h
        } else {
            0.0
        };
        let progress_h = if show_progress {
            cp * 2.0
                + if self.download_total().is_some() {
                    30.0
                } else {
                    6.0
                }
        } else {
            0.0
        };

        let mut content_height = 8.0 + status_h;
        if show_notes {
            content_height += SpacingTokens::MAIN_SECTION_MARGIN + notes_h;
        }
        if show_progress {
            content_height += SpacingTokens::MAIN_SECTION_MARGIN + progress_h;
        }
        content_height += 10.0;

        let (sec_lbl, skip_lbl, pri_lbl) = self.footer_labels(ctx);
        let btn_count = usize::from(sec_lbl.is_some())
            + usize::from(skip_lbl.is_some())
            + usize::from(pri_lbl.is_some());
        let has_footer = btn_count > 0;
        let footer_h = if has_footer {
            WindowFooterSurface::desired_height() + SpacingTokens::WINDOW_FOOTER_MARGIN.vertical()
        } else {
            0.0
        };

        let win_size = ctx.clamp_content_size(
            win_w,
            SpacingTokens::TITLE_BAR_HEIGHT + content_height + footer_h,
            max_work_height_dip,
        );
        let footer_rect = has_footer.then(|| footer_rect_for_window(win_size));
        let scroll_bottom = footer_rect
            .map(|r| r.y - SpacingTokens::WINDOW_FOOTER_MARGIN.top)
            .unwrap_or(win_size.height);
        let scroll_viewport = DipRect::new(
            0.0,
            SpacingTokens::TITLE_BAR_HEIGHT,
            win_w,
            (scroll_bottom - SpacingTokens::TITLE_BAR_HEIGHT).max(0.0),
        );

        let offset = self
            .scroll
            .scroll_y
            .min((content_height - scroll_viewport.height).max(0.0));
        let oy = SpacingTokens::TITLE_BAR_HEIGHT - offset;
        let status_card = DipRect::new(pad_x, 8.0 + oy, card_w, status_h);
        let status_x = status_card.x + cp + 30.0;
        let detail_y = status_card.y + cp + 22.0;
        let status_detail = (detail_h > 0.0)
            .then_some((DipRect::new(status_x, detail_y, status_w, detail_h), detail));
        let meta_rect =
            show_meta.then(|| DipRect::new(status_x, detail_y + detail_h, status_w, 22.0));
        let mut y = status_card.bottom();
        let (notes_card, notes_header, view_full_btn, notes_body, link_rects) = if show_notes {
            y += SpacingTokens::MAIN_SECTION_MARGIN;
            let nc = DipRect::new(pad_x, y, card_w, notes_h);
            let nh = DipRect::new(nc.x + cp, nc.y + cp, inner_w, 22.0);
            let vf = DipRect::new(nh.center_x(), nh.y, inner_w * 0.5, 22.0);
            let nb = DipRect::new(
                nc.x + cp,
                nh.bottom() + if notes_text_h > 0.0 { 6.0 } else { 0.0 },
                inner_w,
                notes_text_h,
            );
            let mut lrs = Vec::with_capacity(links.len());
            for (i, (label, url)) in links.into_iter().enumerate() {
                lrs.push(UpdateLinkTarget {
                    label,
                    url,
                    rect: DipRect::new(nc.x + cp, nb.bottom() + i as f32 * 24.0, inner_w, 22.0),
                });
            }
            y += notes_h;
            (Some(nc), nh, vf, nb, lrs)
        } else {
            (
                None,
                DipRect::ZERO,
                DipRect::ZERO,
                DipRect::ZERO,
                Vec::new(),
            )
        };

        let (progress_card, progress_bar_rect) = if show_progress {
            y += SpacingTokens::MAIN_SECTION_MARGIN;
            let pc = DipRect::new(pad_x, y, card_w, progress_h);
            let pb = DipRect::new(pc.x + cp, pc.y + cp, inner_w, 6.0);
            (Some(pc), pb)
        } else {
            (None, DipRect::ZERO)
        };

        let (secondary_rect, skip_rect, primary_rect) = if let Some(fr) = footer_rect {
            let footer = WindowFooterSurface {
                buttons: (0..btn_count)
                    .map(|_| Button::new("", ButtonVariant::Standard))
                    .collect(),
            };
            let rects = footer.action_rects(fr);
            let mut idx = 0;
            let sr = sec_lbl.map(|_| {
                let r = rects[idx];
                idx += 1;
                r
            });
            let sk = skip_lbl.map(|_| {
                let r = rects[idx];
                idx += 1;
                r
            });
            let pr = pri_lbl.map(|_| rects[idx]);
            (sr, sk, pr)
        } else {
            (None, None, None)
        };

        (
            win_size,
            UpdateLayout {
                scroll_viewport,
                content_height,
                footer_rect,
                status_card,
                status_icon,
                status_title,
                status_detail,
                meta_rect,
                notes_card,
                notes_header,
                view_full_btn,
                notes_body,
                link_rects,
                progress_card,
                progress_bar_rect,
                secondary_rect,
                skip_rect,
                primary_rect,
            },
        )
    }
}

fn is_safe_https_url(url: &str) -> bool {
    let trimmed = url.trim();
    !trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
        && crate::services::http_client::ParsedHttpsUrl::parse(trimmed).is_ok()
}

fn collect_https_links(inlines: &[MarkdownInline], out: &mut Vec<(String, String)>) {
    for inl in inlines {
        if let MarkdownInline::Link { label, url } = inl
            && is_safe_https_url(url)
        {
            out.push((label.clone(), url.clone()));
        }
    }
}

fn render_blocks_text(blocks: &[MarkdownBlock]) -> String {
    let mut lines = Vec::new();
    for b in blocks {
        match b {
            MarkdownBlock::Heading { inlines, .. } | MarkdownBlock::Paragraph { inlines, .. } => {
                lines.push(flatten_inlines(inlines));
            }
            MarkdownBlock::BulletList(items) => {
                for it in items {
                    lines.push(format!("• {}", flatten_inlines(it)));
                }
            }
            MarkdownBlock::NumberedList(items) => {
                for (i, it) in items.iter().enumerate() {
                    lines.push(format!("{}. {}", i + 1, flatten_inlines(it)));
                }
            }
            MarkdownBlock::Table { headers, rows } => {
                let h: Vec<String> = headers.iter().map(|c| flatten_inlines(c)).collect();
                lines.push(h.join(" | "));
                for r in rows {
                    let cells: Vec<String> = r.iter().map(|c| flatten_inlines(c)).collect();
                    lines.push(cells.join(" | "));
                }
            }
        }
    }
    lines.join("\n")
}

fn flatten_inlines(inlines: &[MarkdownInline]) -> String {
    let mut out = String::new();
    for inl in inlines {
        match inl {
            MarkdownInline::Text(t)
            | MarkdownInline::Bold(t)
            | MarkdownInline::Italic(t)
            | MarkdownInline::Code(t) => out.push_str(t),
            MarkdownInline::Link { label, .. } => out.push_str(label),
        }
    }
    out
}

impl NativeView for UpdateWindowView {
    fn surface_id(&self) -> WindowSurfaceId {
        WindowSurfaceId::Update
    }

    fn title(&self, ctx: &ViewContext) -> String {
        ctx.window_title(StringKey::Update)
    }

    fn build_frame(&self, ctx: &ViewContext, max_work_height_dip: f32) -> ViewFrame {
        let (win_size, l) = self.compute_layout(ctx, max_work_height_dip);
        let mut frame = ViewFrame::empty(win_size, self.title(ctx));
        frame.scroll_viewport = Some(l.scroll_viewport);
        frame.content_height = l.content_height;
        frame.footer_rect = l.footer_rect;

        let mut id = 10u64;
        frame
            .controls
            .push(title_bar_close_record(id, frame.title_bar_rect, ctx));
        id += 1;

        if l.notes_card.is_some() {
            frame.controls.push(ControlRecord::button(
                id,
                "Update.BtnViewFullNotes",
                ctx.tr(StringKey::Update_View_Full_Notes),
                l.view_full_btn,
                true,
            ));
            id += 1;
            for (i, link) in l.link_rects.iter().enumerate() {
                frame.controls.push(ControlRecord::button(
                    id,
                    format!("Update.Link.{i}"),
                    link.label.clone(),
                    link.rect,
                    true,
                ));
                id += 1;
            }
        }

        if l.progress_card.is_some() {
            let pct = self
                .download_total()
                .map(|t| (self.snapshot.bytes_received as f64 * 100.0 / t as f64).clamp(0.0, 100.0))
                .unwrap_or(0.0);
            frame.controls.push(ControlRecord::progress(
                id,
                "Update.Progress",
                l.status_title,
                l.progress_bar_rect,
                pct,
                100.0,
            ));
            id += 1;
        }

        frame.clip_content_controls(l.scroll_viewport);
        let (sec_lbl, skip_lbl, pri_lbl) = self.footer_labels(ctx);
        if let (Some(sr), Some(lbl)) = (l.secondary_rect, sec_lbl) {
            frame.controls.push(ControlRecord::button(
                id,
                "Update.SecondaryAction",
                lbl,
                sr,
                true,
            ));
            id += 1;
        }
        if let (Some(skr), Some(lbl)) = (l.skip_rect, skip_lbl) {
            frame.controls.push(ControlRecord::button(
                id,
                "Update.SkipAction",
                lbl,
                skr,
                true,
            ));
            id += 1;
        }
        if let (Some(pr), Some(lbl)) = (l.primary_rect, pri_lbl) {
            frame.controls.push(ControlRecord::button(
                id,
                "Update.PrimaryAction",
                lbl,
                pr,
                true,
            ));
        }
        frame
    }

    fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        frame: &ViewFrame,
        ctx: &ViewContext,
    ) -> Result<(), RenderError> {
        let (_, l) = self.compute_layout(ctx, frame.window_size.height);
        draw_title_bar(
            canvas,
            frame.title_bar_rect,
            "PreySense",
            &ctx.window_subtitle(StringKey::Update),
            self.state_for("BtnClose", true),
            ctx,
        )?;

        canvas.push_clip(l.scroll_viewport);

        // Status card
        canvas.fill_rounded_rect(l.status_card, RadiiTokens::CARD, ctx.theme.card_bg)?;
        let icon_color = match self.snapshot.state {
            UpdateState::UpToDate | UpdateState::ReadyToInstall => ctx.theme.success_text,
            UpdateState::Failed => ctx.theme.warning_text,
            UpdateState::Cancelled => ctx.theme.text_secondary,
            _ => ctx.theme.accent,
        };
        let cp = SpacingTokens::CARD_PADDING;
        ThemedIcon::stroke(l.status_icon).draw(
            canvas,
            DipRect::new(l.status_card.x + cp, l.status_card.y + cp + 1.0, 20.0, 20.0),
            icon_color,
        )?;
        let title_fmt = TextFormatKey::new(
            TypographyTokens::FONT_FAMILY,
            TypographyTokens::FONT_SIZE_TITLE,
            TextWeight::SemiBold,
            ctx.locale.code(),
        );
        canvas.draw_text(
            l.status_title,
            DipRect::new(
                l.status_card.x + cp + 30.0,
                l.status_card.y + cp,
                l.status_card.width - cp * 2.0 - 30.0,
                22.0,
            ),
            &title_fmt,
            ctx.theme.text_primary,
            None,
        )?;
        if let Some((rect, detail)) = &l.status_detail {
            draw_wrapped_text(
                canvas,
                *rect,
                detail,
                TypographyTokens::FONT_SIZE_BODY,
                TextWeight::Normal,
                ctx.theme.text_secondary,
                ctx,
            )?;
        }
        if let (Some(mr), Some(rel)) = (l.meta_rect, self.snapshot.release.as_ref()) {
            let meta = format!(
                "{}  →  v{}{}",
                self.snapshot.current_version,
                rel.version.format_display(),
                rel.asset_size_bytes
                    .map(|b| format!("  ·  {}", Self::format_bytes(b)))
                    .unwrap_or_default()
            );
            let m_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::SemiBold,
                ctx.locale.code(),
            )
            .with_tabular(true);
            canvas.draw_text(&meta, mr, &m_fmt, ctx.theme.accent, None)?;
        }

        // Release notes card
        if let Some(nc) = l.notes_card {
            canvas.fill_rounded_rect(nc, RadiiTokens::CARD, ctx.theme.card_bg)?;
            draw_section_header(
                canvas,
                DipRect::new(
                    l.notes_header.x,
                    l.notes_header.y,
                    (l.view_full_btn.x - l.notes_header.x - 4.0).max(0.0),
                    l.notes_header.height,
                ),
                None,
                ctx.tr(StringKey::Update_Whats_New),
                None,
                None,
                ctx,
            )?;
            let link_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Medium,
                ctx.locale.code(),
            )
            .with_align(TextAlign::Trailing, VerticalAlign::Center)
            .with_ellipsis(true);
            canvas.draw_text(
                ctx.tr(StringKey::Update_View_Full_Notes),
                l.view_full_btn,
                &link_fmt,
                ctx.theme.accent,
                None,
            )?;
            if !l.notes_body.is_empty() {
                draw_wrapped_text(
                    canvas,
                    l.notes_body,
                    &render_blocks_text(&self.parsed_blocks),
                    TypographyTokens::FONT_SIZE_BODY,
                    TextWeight::Normal,
                    ctx.theme.text_primary,
                    ctx,
                )?;
            }
            let row_link_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Medium,
                ctx.locale.code(),
            )
            .with_align(TextAlign::Leading, VerticalAlign::Center)
            .with_ellipsis(true);
            for link in &l.link_rects {
                canvas.draw_text(
                    &format!("↗ {}", link.label),
                    link.rect,
                    &row_link_fmt,
                    ctx.theme.accent,
                    None,
                )?;
            }
        }

        // Progress card
        if let Some(pc) = l.progress_card {
            canvas.fill_rounded_rect(pc, RadiiTokens::CARD, ctx.theme.card_bg)?;
            canvas.fill_rounded_rect(l.progress_bar_rect, 3.0, ctx.theme.control_track)?;
            let frac = self
                .download_total()
                .map(|t| (self.snapshot.bytes_received as f32 / t as f32).clamp(0.0, 1.0))
                .unwrap_or(0.35);
            canvas.fill_rounded_rect(
                DipRect::new(
                    l.progress_bar_rect.x,
                    l.progress_bar_rect.y,
                    l.progress_bar_rect.width * frac,
                    l.progress_bar_rect.height,
                ),
                3.0,
                ctx.theme.accent,
            )?;
            if let Some(total) = self.download_total() {
                let left_txt = format!(
                    "{} / {} ({:.0}%)",
                    Self::format_bytes(self.snapshot.bytes_received),
                    Self::format_bytes(total),
                    frac * 100.0
                );
                let p_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_CAPTION,
                    TextWeight::Normal,
                    ctx.locale.code(),
                )
                .with_tabular(true);
                canvas.draw_text(
                    &left_txt,
                    DipRect::new(
                        l.progress_bar_rect.x,
                        l.progress_bar_rect.bottom() + 6.0,
                        l.progress_bar_rect.width,
                        18.0,
                    ),
                    &p_fmt,
                    ctx.theme.text_secondary,
                    None,
                )?;
            }
        }

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        sc.scroll_by(0.0);
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)?;

        if let Some(fr) = l.footer_rect {
            let (sec_lbl, skip_lbl, pri_lbl) = self.footer_labels(ctx);
            let mut buttons = Vec::new();
            if let Some(lbl) = sec_lbl {
                let mut b = Button::new(lbl, ButtonVariant::Standard);
                b.state = self.state_for("Update.SecondaryAction", true);
                buttons.push(b);
            }
            if let Some(lbl) = skip_lbl {
                let mut b = Button::new(lbl, ButtonVariant::Standard);
                b.state = self.state_for("Update.SkipAction", true);
                buttons.push(b);
            }
            if let Some(lbl) = pri_lbl {
                let mut b = Button::primary(lbl);
                b.state = self.state_for("Update.PrimaryAction", true);
                buttons.push(b);
            }
            let footer = WindowFooterSurface { buttons };
            footer.draw(canvas, fr, &ctx.theme, ctx.locale.code())?;
        }
        Ok(())
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let next = frame.hit_control(pt).map(|c| c.automation_id.clone());
        if next != self.hovered_id {
            self.hovered_id = next;
            true
        } else {
            false
        }
    }

    fn handle_pointer_down(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        if button == MouseButton::Left {
            let frame = self.build_frame(ctx, ctx.max_work_height_dip);
            self.pressed_id = frame.hit_control(pt).map(|c| c.automation_id.clone());
        }
        Vec::new()
    }

    fn handle_pointer_up(
        &mut self,
        pt: DipPoint,
        button: MouseButton,
        ctx: &ViewContext,
    ) -> Vec<ViewAction> {
        let pressed = self.pressed_id.take();
        if button != MouseButton::Left {
            return Vec::new();
        }
        let (_, l) = self.compute_layout(ctx, ctx.max_work_height_dip);
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let Some(hit) = frame.hit_control(pt) else {
            return Vec::new();
        };
        if pressed.as_deref() != Some(hit.automation_id.as_str()) {
            return Vec::new();
        }
        let id = hit.automation_id.as_str();
        if id == "BtnClose" {
            return vec![ViewAction::CloseWindow(WindowSurfaceId::Update)];
        }
        if id == "Update.BtnViewFullNotes" {
            let url = self
                .snapshot
                .release
                .as_ref()
                .map(|r| r.html_url.as_str())
                .unwrap_or(RELEASES_URL);
            if is_trusted_github_url(url) {
                return vec![ViewAction::OpenTrustedHttpsUrl(url.to_string())];
            }
            return Vec::new();
        }
        if let Some(rest) = id.strip_prefix("Update.Link.")
            && let Ok(idx) = rest.parse::<usize>()
            && let Some(link) = l.link_rects.get(idx)
            && is_safe_https_url(&link.url)
        {
            return vec![ViewAction::OpenTrustedHttpsUrl(link.url.clone())];
        }
        if id == "Update.SkipAction"
            && let Some(rel) = self.snapshot.release.as_ref()
        {
            return vec![ViewAction::UpdateSkipVersion(rel.tag_name.clone())];
        }
        if id == "Update.SecondaryAction" {
            return match self.snapshot.state {
                UpdateState::Checking | UpdateState::Downloading => vec![ViewAction::UpdateCancel],
                _ => vec![ViewAction::UpdateLater],
            };
        }
        if id == "Update.PrimaryAction" {
            return match self.snapshot.state {
                UpdateState::UpToDate | UpdateState::Failed => vec![ViewAction::UpdateCheckNow],
                UpdateState::UpdateAvailable => vec![ViewAction::UpdateDownload],
                UpdateState::Cancelled => vec![if self.snapshot.release.is_some() {
                    ViewAction::UpdateDownload
                } else {
                    ViewAction::UpdateRetry
                }],
                UpdateState::ReadyToInstall => vec![ViewAction::UpdateInstallAndRestart],
                _ => Vec::new(),
            };
        }
        Vec::new()
    }

    fn handle_mouse_wheel(&mut self, _pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        if let Some(vp) = frame.scroll_viewport {
            self.scroll.viewport_height = vp.height;
            self.scroll.content_height = frame.content_height;
            let prev = self.scroll.scroll_y;
            self.scroll.scroll_by(-delta_notches * 48.0);
            return (self.scroll.scroll_y - prev).abs() > 0.1;
        }
        false
    }

    fn handle_key_down(&mut self, key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        if key == vk::ESCAPE {
            vec![ViewAction::CloseWindow(WindowSurfaceId::Update)]
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update_policy::ReleaseVersion;
    use preysense_i18n::Locale;
    use preysense_ui::theme::ThemeTokens;

    #[test]
    fn compact_status_keeps_safety_details_and_progress_inside_their_cards() {
        let pad = SpacingTokens::CARD_PADDING;
        for locale in Locale::ALL {
            let ctx = ViewContext::new(WindowSurfaceId::Update, ThemeTokens::default(), locale);
            let mut view = UpdateWindowView::default();
            view.snapshot.state = UpdateState::Checking;
            view.scroll.scroll_y = 400.0;
            let (_, checking) = view.compute_layout(&ctx, 900.0);
            assert!(checking.status_detail.is_none());
            assert_eq!(checking.status_card.y, checking.scroll_viewport.y + 8.0);
            assert_eq!(checking.status_card.height, pad * 2.0 + 22.0);
            assert_eq!(checking.progress_card.unwrap().height, pad * 2.0 + 6.0);
            let frame = view.build_frame(&ctx, 900.0);
            assert_eq!(
                frame.find_control("Update.Progress").unwrap().name,
                ctx.tr(StringKey::Update_Checking)
            );

            for (state, key) in [
                (UpdateState::Verifying, StringKey::Update_Verifying_Subtitle),
                (
                    UpdateState::ReadyToInstall,
                    StringKey::Update_Ready_Subtitle,
                ),
                (UpdateState::Cancelled, StringKey::Update_Cancelled_Subtitle),
                (UpdateState::Failed, StringKey::Update_Error_Generic),
            ] {
                view.snapshot.state = state;
                let (_, layout) = view.compute_layout(&ctx, 900.0);
                let (detail, text) = layout.status_detail.unwrap();
                assert_eq!(text, ctx.tr(key));
                assert_eq!(detail.bottom(), layout.status_card.bottom() - pad);
                assert!(layout.status_card.bottom() <= layout.scroll_viewport.bottom());
            }
        }
    }

    #[test]
    fn update_window_drops_unsafe_links_and_keeps_https_links_only() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Update,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        assert_eq!(ctx.spec.width_dip, 480);
        assert!(ctx.spec.show_in_taskbar);
        assert_eq!(ctx.spec.automation_id, "Update.Window");

        let view = UpdateWindowView::new(UpdateSnapshot {
            state: UpdateState::UpdateAvailable,
            current_version: "3.4.8.5".to_string(),
            release: Some(UpdateReleaseInfo {
                version: ReleaseVersion {
                    major: 3,
                    minor: 4,
                    patch: 8,
                    revision: 6,
                },
                tag_name: "v3.4.8.6".to_string(),
                published_at: None,
                html_url: "https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.8.6".to_string(),
                release_notes: "## Notes\n- [Safe](https://github.com/hammadzaigham/PreySense)\n- [BadHttp](http://evil.example/x)\n- [BadJs](javascript:alert(1))\n- [BadFile](file:///C:/Windows/System32/cmd.exe)\n- [BadUserinfo](https://user@evil.example/x)\n- [BadPort](https://evil.example:8443/x)\n<script>boom()</script>".to_string(),
                asset_name: "PreySense.exe".to_string(),
                download_url: "https://github.com/hammadzaigham/PreySense/releases/download/v3.4.8.6/PreySense.exe".to_string(),
                asset_size_bytes: Some(8_192_000),
                expected_sha256: None,
            }),
            ..Default::default()
        });

        let (_, layout) = view.compute_layout(&ctx, 900.0);
        assert!(layout.status_detail.is_none());
        let meta = layout.meta_rect.unwrap();
        assert_eq!(
            meta.y,
            layout.status_card.y + SpacingTokens::CARD_PADDING + 22.0
        );
        assert_eq!(
            meta.bottom(),
            layout.status_card.bottom() - SpacingTokens::CARD_PADDING
        );
        let short = view.build_frame(&ctx, 200.0);
        assert!(short.find_control("Update.Link.0").unwrap().is_offscreen);
        assert!(
            !short
                .find_control("Update.SkipAction")
                .unwrap()
                .is_offscreen
        );

        let links = view.safe_links();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Safe");
        assert_eq!(links[0].1, "https://github.com/hammadzaigham/PreySense");
        let frame = view.build_frame(&ctx, 900.0);
        assert!(frame.find_control("Update.Link.0").is_some());
        assert!(frame.find_control("Update.Link.1").is_none());
        assert!(frame.find_control("Update.PrimaryAction").is_some());
        assert!(frame.find_control("Update.SkipAction").is_some());
    }
}
