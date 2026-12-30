//! `Update.Window` native view (`Width=480`, `SizeToContent="Height"`, `ShowInTaskbar=true`)
//! matching `UpdateWindow.xaml` and Worker E2 requirements:
//! - Version header (`current -> new`, size, date).
//! - Status & progress bar card.
//! - Release notes rendered from `markdown_notes::parse_release_notes` blocks
//!   (clickable HTTPS links ONLY; non-HTTPS / `javascript:` dropped completely).
//! - Check / Download / Install / Later / Retry / Cancel actions.

use std::cell::RefCell;

use preysense_core::updater::UpdateState;
use preysense_i18n::StringKey;
use preysense_ui::controls::{
    Button, ButtonVariant, InteractionState, ScrollViewState, ThemedIcon, WindowFooterSurface,
};
use preysense_ui::dpi::{DipPoint, DipRect, DipSize};
use preysense_ui::renderer::{
    Canvas, RenderError, TextAlign, TextFormatKey, TextStyleSpan, TextWeight, VerticalAlign,
    measure_styled_text_height,
};
use preysense_ui::theme::{RadiiTokens, SpacingTokens, TypographyTokens};
use preysense_ui::window::MouseButton;

use crate::markdown_notes::{MarkdownBlock, MarkdownInline, parse_release_notes};
use crate::update_policy::{
    RELEASES_URL, UpdateError, UpdateReleaseInfo, civil_from_days, display_version,
    is_trusted_github_url, parse_timestamp,
};
use crate::window_specs::WindowSurfaceId;

use super::common::{
    ControlRecord, NativeView, ViewAction, ViewContext, ViewFrame, draw_scrollbar_if_needed,
    draw_section_header, draw_title_bar, draw_wrapped_text, estimate_wrapped_lines,
    footer_rect_for_window, title_bar_close_record,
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
    /// Typed failure localized at render time; takes precedence over `error_message`.
    pub error: Option<UpdateError>,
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
            error: None,
        }
    }
}

const NOTE_BODY_SIZE: f32 = 12.5;
const NOTE_BODY_LINE_H: f32 = 18.0;
const NOTE_CODE_SIZE: f32 = 11.5;
const NOTE_HEADING_TOP_GAP: f32 = 14.0;
const NOTE_HEADING_BOTTOM_GAP: f32 = 5.0;
const NOTE_LIST_ITEM_GAP: f32 = 6.0;
const NOTE_PARAGRAPH_GAP: f32 = 7.0;
const NOTE_BULLET_INDENT: f32 = 15.0;
const NOTE_NUMBER_INDENT: f32 = 24.0;
const NOTE_NUMBER_GUTTER: f32 = 18.0;
const NOTE_HEADER_DIVIDER_TOP: f32 = 8.0;
const NOTE_HEADER_DIVIDER_BOTTOM: f32 = 10.0;
const NOTE_LINKS_DIVIDER_TOP: f32 = 10.0;
const NOTE_LINKS_DIVIDER_BOTTOM: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpanRole {
    Bold,
    Italic,
    Code,
    Link,
}

#[derive(Debug, Clone)]
struct StyledRun {
    start_utf16: u32,
    length_utf16: u32,
    role: SpanRole,
}

#[derive(Debug, Clone)]
struct PreparedText {
    text: String,
    runs: Vec<StyledRun>,
}

impl PreparedText {
    fn from_inlines(inlines: &[MarkdownInline]) -> Self {
        let mut text = String::new();
        let mut runs = Vec::new();
        let mut cursor_utf16 = 0u32;
        for inl in inlines {
            let (piece, role) = match inl {
                MarkdownInline::Text(t) => (t.as_str(), None),
                MarkdownInline::Bold(t) => (t.as_str(), Some(SpanRole::Bold)),
                MarkdownInline::Italic(t) => (t.as_str(), Some(SpanRole::Italic)),
                MarkdownInline::Code(t) => (t.as_str(), Some(SpanRole::Code)),
                MarkdownInline::Link { label, url } => (
                    label.as_str(),
                    is_safe_https_url(url).then_some(SpanRole::Link),
                ),
            };
            let len_utf16 = piece.encode_utf16().count() as u32;
            text.push_str(piece);
            if let Some(role) = role
                && len_utf16 > 0
            {
                runs.push(StyledRun {
                    start_utf16: cursor_utf16,
                    length_utf16: len_utf16,
                    role,
                });
            }
            cursor_utf16 += len_utf16;
        }
        Self { text, runs }
    }

    fn style_spans(&self, theme: Option<&preysense_ui::theme::ThemeTokens>) -> Vec<TextStyleSpan> {
        self.runs
            .iter()
            .map(|r| match r.role {
                SpanRole::Bold => TextStyleSpan {
                    start_utf16: r.start_utf16,
                    length_utf16: r.length_utf16,
                    weight: Some(TextWeight::SemiBold),
                    italic: false,
                    monospace: false,
                    font_size: None,
                    color: theme.map(|t| t.text_primary),
                },
                SpanRole::Italic => TextStyleSpan {
                    start_utf16: r.start_utf16,
                    length_utf16: r.length_utf16,
                    weight: None,
                    italic: true,
                    monospace: false,
                    font_size: None,
                    color: None,
                },
                SpanRole::Code => TextStyleSpan {
                    start_utf16: r.start_utf16,
                    length_utf16: r.length_utf16,
                    weight: None,
                    italic: false,
                    monospace: true,
                    font_size: Some(NOTE_CODE_SIZE),
                    color: theme.map(|t| t.text_primary),
                },
                SpanRole::Link => TextStyleSpan {
                    start_utf16: r.start_utf16,
                    length_utf16: r.length_utf16,
                    weight: Some(TextWeight::Medium),
                    italic: false,
                    monospace: false,
                    font_size: None,
                    color: theme.map(|t| t.accent),
                },
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
enum NoteLineKind {
    Heading {
        level: u8,
        content: PreparedText,
    },
    Paragraph {
        secondary: bool,
        content: PreparedText,
    },
    BulletItem {
        content: PreparedText,
    },
    NumberedItem {
        index: usize,
        content: PreparedText,
    },
    TableRow {
        is_header: bool,
        cells: Vec<PreparedText>,
    },
}

#[derive(Debug, Clone)]
struct NoteLineLayout {
    kind: NoteLineKind,
    rect: DipRect,
    #[cfg(test)]
    top_gap: f32,
}

#[derive(Debug, Clone)]
struct MeasuredNotesCache {
    rev: u64,
    width_bits: u32,
    locale: &'static str,
    heights: Vec<f32>,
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
    notes_header_divider_y: f32,
    view_full_btn: DipRect,
    notes_lines: Vec<NoteLineLayout>,
    notes_links_divider_y: Option<f32>,
    link_rects: Vec<UpdateLinkTarget>,
    progress_card: Option<DipRect>,
    progress_bar_rect: DipRect,
    secondary_rect: Option<DipRect>,
    primary_rect: Option<DipRect>,
}

#[derive(Debug)]
pub struct UpdateWindowView {
    pub snapshot: UpdateSnapshot,
    parsed_blocks: Vec<MarkdownBlock>,
    notes_source: Option<String>,
    note_items: Vec<(NoteLineKind, f32)>,
    notes_rev: u64,
    notes_cache: RefCell<Option<MeasuredNotesCache>>,
    notes_links: Vec<(String, String)>,
    #[cfg(test)]
    notes_render_count: usize,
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
        let mut view = Self {
            snapshot: UpdateSnapshot::default(),
            parsed_blocks: Vec::new(),
            notes_source: None,
            note_items: Vec::new(),
            notes_rev: 0,
            notes_cache: RefCell::new(None),
            notes_links: Vec::new(),
            #[cfg(test)]
            notes_render_count: 0,
            scroll: ScrollViewState::default(),
            hovered_id: None,
            pressed_id: None,
        };
        view.set_snapshot(snapshot);
        view
    }

    pub fn set_snapshot(&mut self, snapshot: UpdateSnapshot) {
        let notes = snapshot.release.as_ref().map(|r| r.release_notes.as_str());
        if notes != self.notes_source.as_deref() {
            self.notes_source = notes.map(ToOwned::to_owned);
            self.parsed_blocks = notes
                .map(|n| parse_release_notes(Some(n)))
                .unwrap_or_default();
            self.note_items = build_note_items(&self.parsed_blocks);
            self.notes_rev = self.notes_rev.wrapping_add(1);
            *self.notes_cache.borrow_mut() = None;
            self.notes_links = self.safe_links();
            #[cfg(test)]
            if notes.is_some() {
                self.notes_render_count += 1;
            }
        }
        self.snapshot = snapshot;
    }

    fn note_heights(&self, inner_w: f32, locale: &'static str) -> Vec<f32> {
        let width_bits = inner_w.to_bits();
        if let Some(cached) = self.notes_cache.borrow().as_ref()
            && cached.rev == self.notes_rev
            && cached.width_bits == width_bits
            && cached.locale == locale
        {
            return cached.heights.clone();
        }
        let heights: Vec<f32> = self
            .note_items
            .iter()
            .map(|(kind, _)| measure_note_item(kind, inner_w, locale))
            .collect();
        *self.notes_cache.borrow_mut() = Some(MeasuredNotesCache {
            rev: self.notes_rev,
            width_bits,
            locale,
            heights: heights.clone(),
        });
        heights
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

    fn error_text(&self, ctx: &ViewContext) -> Option<String> {
        self.snapshot
            .error
            .map(|e| e.localize(ctx.locale))
            .or_else(|| self.snapshot.error_message.clone())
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
                display_version(&self.snapshot.current_version),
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
            UpdateState::ReadyToInstall | UpdateState::Installing => match self.error_text(ctx) {
                Some(error) => (
                    "Lucide.TriangleAlert",
                    ctx.tr(StringKey::Update_Failed),
                    error,
                ),
                None => (
                    "Lucide.Check",
                    ctx.tr(StringKey::Update_Ready),
                    ctx.tr(StringKey::Update_Ready_Subtitle).to_string(),
                ),
            },
            UpdateState::Cancelled => (
                "Lucide.X",
                ctx.tr(StringKey::Update_Cancelled),
                ctx.tr(StringKey::Update_Cancelled_Subtitle).to_string(),
            ),
            UpdateState::Failed => (
                "Lucide.TriangleAlert",
                ctx.tr(StringKey::Update_Failed),
                self.error_text(ctx)
                    .unwrap_or_else(|| ctx.tr(StringKey::Update_Error_Generic).to_string()),
            ),
        }
    }

    fn footer_labels(&self, ctx: &ViewContext) -> (Option<String>, Option<String>) {
        // (secondary, primary)
        let label = |key| Some(ctx.tr(key).to_string());
        match self.snapshot.state {
            UpdateState::Idle | UpdateState::Checking | UpdateState::Downloading => {
                (label(StringKey::Cancel), None)
            }
            UpdateState::UpToDate => (None, label(StringKey::Update_Check_Again)),
            UpdateState::UpdateAvailable => (label(StringKey::Later), label(StringKey::Update_Now)),
            UpdateState::Verifying | UpdateState::Installing => (None, None),
            UpdateState::ReadyToInstall => (
                label(StringKey::Later),
                label(StringKey::Update_Restart_Install),
            ),
            UpdateState::Cancelled | UpdateState::Failed => (None, label(StringKey::Retry)),
        }
    }

    fn meta_text(&self, rel: &UpdateReleaseInfo, ctx: &ViewContext) -> String {
        let mut meta = format!(
            "{}  →  v{}",
            display_version(&self.snapshot.current_version),
            rel.version.format_display()
        );
        if let Some(bytes) = rel.asset_size_bytes.filter(|&b| b > 0) {
            meta.push_str("  ·  ");
            meta.push_str(&Self::format_bytes(bytes));
        }
        if let Some(date) = rel
            .published_at
            .as_deref()
            .and_then(parse_timestamp)
            .and_then(|ts| format_local_short_date(ts, ctx.locale.code()))
        {
            meta.push_str("  ·  ");
            meta.push_str(&date);
        }
        meta
    }

    fn progress_text(&self) -> (String, String) {
        let received = self.snapshot.bytes_received;
        let left = match self.download_total() {
            Some(total) => {
                let pct = (received as f64 * 100.0 / total as f64).clamp(0.0, 100.0);
                format!(
                    "{} / {} ({pct:.0}%)",
                    Self::format_bytes(received),
                    Self::format_bytes(total)
                )
            }
            None => Self::format_bytes(received),
        };
        let mut right = Vec::new();
        if self.snapshot.speed_bytes_per_sec > 1024.0 {
            right.push(format!(
                "{}/s",
                Self::format_bytes(self.snapshot.speed_bytes_per_sec as u64)
            ));
        }
        if let Some(eta) = self.snapshot.eta_seconds.filter(|&s| s >= 1) {
            right.push(format!("{eta}s"));
        }
        (left, right.join(" · "))
    }

    fn action_for(&self, id: &str, links: &[UpdateLinkTarget]) -> Vec<ViewAction> {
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
            && let Some(link) = links.get(idx)
            && is_safe_https_url(&link.url)
        {
            return vec![ViewAction::OpenTrustedHttpsUrl(link.url.clone())];
        }
        if id == "Update.SecondaryAction" {
            return match self.snapshot.state {
                UpdateState::Idle | UpdateState::Checking | UpdateState::Downloading => {
                    vec![ViewAction::UpdateCancel]
                }
                _ => vec![ViewAction::UpdateLater],
            };
        }
        if id == "Update.PrimaryAction" {
            return match self.snapshot.state {
                UpdateState::UpToDate | UpdateState::Failed => vec![ViewAction::UpdateCheckNow],
                UpdateState::UpdateAvailable => vec![ViewAction::UpdateDownload],
                UpdateState::Cancelled => vec![ViewAction::UpdateRetry],
                UpdateState::ReadyToInstall => vec![ViewAction::UpdateInstallAndRestart],
                _ => Vec::new(),
            };
        }
        Vec::new()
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
        let note_heights = if show_notes && !self.note_items.is_empty() {
            self.note_heights(inner_w, ctx.locale.code())
        } else {
            Vec::new()
        };
        let notes_body_h: f32 = self
            .note_items
            .iter()
            .zip(note_heights.iter())
            .map(|((_, gap), h)| gap + h)
            .sum();
        let links = &self.notes_links;
        let links_h = if links.is_empty() {
            0.0
        } else {
            (if notes_body_h > 0.0 {
                NOTE_LINKS_DIVIDER_TOP + 1.0 + NOTE_LINKS_DIVIDER_BOTTOM
            } else {
                0.0
            }) + 24.0 * links.len() as f32
                - 2.0
        };
        let notes_h = if show_notes {
            cp * 2.0
                + 22.0
                + if notes_body_h > 0.0 || !links.is_empty() {
                    NOTE_HEADER_DIVIDER_TOP + 1.0 + NOTE_HEADER_DIVIDER_BOTTOM
                } else {
                    0.0
                }
                + notes_body_h
                + links_h
        } else {
            0.0
        };
        let progress_h = if show_progress {
            cp * 2.0
                + if self.snapshot.state == UpdateState::Downloading {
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
        let (sec_lbl, pri_lbl) = self.footer_labels(ctx);
        let btn_count = usize::from(sec_lbl.is_some()) + usize::from(pri_lbl.is_some());
        let has_footer = btn_count > 0;
        if !has_footer {
            content_height += 10.0;
        }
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
        let (
            notes_card,
            notes_header,
            notes_header_divider_y,
            view_full_btn,
            notes_lines,
            notes_links_divider_y,
            link_rects,
        ) = if show_notes {
            y += SpacingTokens::MAIN_SECTION_MARGIN;
            let nc = DipRect::new(pad_x, y, card_w, notes_h);
            let nh = DipRect::new(nc.x + cp, nc.y + cp, inner_w, 22.0);
            let vf = DipRect::new(nh.center_x(), nh.y, inner_w * 0.5, 22.0);
            let divider_y = nh.bottom() + NOTE_HEADER_DIVIDER_TOP;
            let mut cur_y = if notes_body_h > 0.0 || !links.is_empty() {
                divider_y + 1.0 + NOTE_HEADER_DIVIDER_BOTTOM
            } else {
                nh.bottom()
            };
            let mut lines = Vec::with_capacity(self.note_items.len());
            for ((kind, top_gap), h) in self.note_items.iter().zip(note_heights.iter()) {
                cur_y += *top_gap;
                lines.push(NoteLineLayout {
                    kind: kind.clone(),
                    rect: DipRect::new(nc.x + cp, cur_y, inner_w, *h),
                    #[cfg(test)]
                    top_gap: *top_gap,
                });
                cur_y += *h;
            }
            let links_div_y = if !links.is_empty() && notes_body_h > 0.0 {
                let dy = cur_y + NOTE_LINKS_DIVIDER_TOP;
                cur_y = dy + 1.0 + NOTE_LINKS_DIVIDER_BOTTOM;
                Some(dy)
            } else {
                None
            };
            let mut lrs = Vec::with_capacity(links.len());
            for (i, (label, url)) in links.iter().enumerate() {
                lrs.push(UpdateLinkTarget {
                    label: label.clone(),
                    url: url.clone(),
                    rect: DipRect::new(nc.x + cp, cur_y + i as f32 * 24.0, inner_w, 22.0),
                });
            }
            y += notes_h;
            (Some(nc), nh, divider_y, vf, lines, links_div_y, lrs)
        } else {
            (
                None,
                DipRect::ZERO,
                0.0,
                DipRect::ZERO,
                Vec::new(),
                None,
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

        let (secondary_rect, primary_rect) = if let Some(fr) = footer_rect {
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
            let pr = pri_lbl.map(|_| rects[idx]);
            (sr, pr)
        } else {
            (None, None)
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
                notes_header_divider_y,
                view_full_btn,
                notes_lines,
                notes_links_divider_y,
                link_rects,
                progress_card,
                progress_bar_rect,
                secondary_rect,
                primary_rect,
            },
        )
    }
}

/// Formats a Unix timestamp as a short date in the local time zone.
fn format_local_short_date(unix_secs: i64, locale: &str) -> Option<String> {
    use preysense_platform::windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use preysense_platform::windows::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx};
    use preysense_platform::windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    use preysense_platform::windows_core::{HSTRING, PCWSTR};

    const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
    let ticks = unix_secs
        .checked_mul(10_000_000)?
        .checked_add(UNIX_EPOCH_TICKS)?;
    if ticks < 0 {
        return None;
    }
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME::default();
    // SAFETY: Both pointers refer to valid `FILETIME` values for this call.
    unsafe { FileTimeToLocalFileTime(&utc, &mut local) }.ok()?;
    let local_ticks = (i64::from(local.dwHighDateTime) << 32) | i64::from(local.dwLowDateTime);
    let local_secs = (local_ticks - UNIX_EPOCH_TICKS).div_euclid(10_000_000);
    let (year, month, day) = civil_from_days(local_secs.div_euclid(86_400));
    let date = SYSTEMTIME {
        wYear: u16::try_from(year).ok()?,
        wMonth: month as u16,
        wDay: day as u16,
        ..SYSTEMTIME::default()
    };
    let locale_w = HSTRING::from(locale);
    let mut buf = [0u16; 80];
    // SAFETY: `locale_w` and `date` are valid and `buf` is a writable UTF-16 buffer.
    let len = unsafe {
        GetDateFormatEx(
            PCWSTR(locale_w.as_ptr()),
            DATE_SHORTDATE,
            Some(&date),
            PCWSTR::null(),
            Some(&mut buf),
            PCWSTR::null(),
        )
    };
    if len <= 1 {
        return Some(format!("{year:04}-{month:02}-{day:02}"));
    }
    Some(String::from_utf16_lossy(
        &buf[..(len as usize - 1).min(buf.len())],
    ))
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

fn heading_font_size(level: u8) -> f32 {
    match level {
        1 => TypographyTokens::FONT_SIZE_TITLE,
        2 => TypographyTokens::FONT_SIZE_SECTION,
        _ => NOTE_BODY_SIZE,
    }
}

fn note_format(size: f32, weight: TextWeight, locale: &str) -> TextFormatKey {
    TextFormatKey::new(TypographyTokens::FONT_FAMILY, size, weight, locale)
        .with_wrap(true)
        .with_align(TextAlign::Leading, VerticalAlign::Top)
}

fn build_note_items(blocks: &[MarkdownBlock]) -> Vec<(NoteLineKind, f32)> {
    let mut out: Vec<(NoteLineKind, f32)> = Vec::new();
    for block in blocks {
        let is_first = out.is_empty();
        match block {
            MarkdownBlock::Heading { level, inlines } => {
                let gap = if is_first { 0.0 } else { NOTE_HEADING_TOP_GAP };
                out.push((
                    NoteLineKind::Heading {
                        level: *level,
                        content: PreparedText::from_inlines(inlines),
                    },
                    gap,
                ));
            }
            MarkdownBlock::Paragraph { secondary, inlines } => {
                let gap = if is_first {
                    0.0
                } else if matches!(out.last().map(|(k, _)| k), Some(NoteLineKind::Heading { .. }))
                {
                    NOTE_HEADING_BOTTOM_GAP
                } else {
                    NOTE_PARAGRAPH_GAP
                };
                out.push((
                    NoteLineKind::Paragraph {
                        secondary: *secondary,
                        content: PreparedText::from_inlines(inlines),
                    },
                    gap,
                ));
            }
            MarkdownBlock::BulletList(items) => {
                for (idx, it) in items.iter().enumerate() {
                    let gap = if is_first && idx == 0 {
                        0.0
                    } else if idx == 0 {
                        if matches!(
                            out.last().map(|(k, _)| k),
                            Some(NoteLineKind::Heading { .. })
                        ) {
                            NOTE_HEADING_BOTTOM_GAP
                        } else {
                            NOTE_PARAGRAPH_GAP
                        }
                    } else {
                        NOTE_LIST_ITEM_GAP
                    };
                    out.push((
                        NoteLineKind::BulletItem {
                            content: PreparedText::from_inlines(it),
                        },
                        gap,
                    ));
                }
            }
            MarkdownBlock::NumberedList(items) => {
                for (idx, it) in items.iter().enumerate() {
                    let gap = if is_first && idx == 0 {
                        0.0
                    } else if idx == 0 {
                        if matches!(
                            out.last().map(|(k, _)| k),
                            Some(NoteLineKind::Heading { .. })
                        ) {
                            NOTE_HEADING_BOTTOM_GAP
                        } else {
                            NOTE_PARAGRAPH_GAP
                        }
                    } else {
                        NOTE_LIST_ITEM_GAP
                    };
                    out.push((
                        NoteLineKind::NumberedItem {
                            index: idx + 1,
                            content: PreparedText::from_inlines(it),
                        },
                        gap,
                    ));
                }
            }
            MarkdownBlock::Table { headers, rows } => {
                let header_gap = if is_first {
                    0.0
                } else if matches!(out.last().map(|(k, _)| k), Some(NoteLineKind::Heading { .. }))
                {
                    NOTE_HEADING_BOTTOM_GAP
                } else {
                    NOTE_PARAGRAPH_GAP
                };
                out.push((
                    NoteLineKind::TableRow {
                        is_header: true,
                        cells: headers
                            .iter()
                            .map(|c| PreparedText::from_inlines(c))
                            .collect(),
                    },
                    header_gap,
                ));
                for r in rows {
                    out.push((
                        NoteLineKind::TableRow {
                            is_header: false,
                            cells: r.iter().map(|c| PreparedText::from_inlines(c)).collect(),
                        },
                        4.0,
                    ));
                }
            }
        }
    }
    out
}

fn measure_prepared(
    prepared: &PreparedText,
    width: f32,
    size: f32,
    weight: TextWeight,
    line_height: Option<f32>,
    locale: &str,
) -> f32 {
    if prepared.text.trim().is_empty() {
        return 0.0;
    }
    let fmt = note_format(size, weight, locale);
    let spans = prepared.style_spans(None);
    measure_styled_text_height(&prepared.text, &fmt, width, &spans, line_height)
        .unwrap_or_else(|| {
            let lh = line_height.unwrap_or(size * 1.38);
            estimate_wrapped_lines(&prepared.text, width, size * 0.49) as f32 * lh
        })
        .ceil()
}

fn measure_note_item(kind: &NoteLineKind, inner_w: f32, locale: &str) -> f32 {
    match kind {
        NoteLineKind::Heading { level, content } => {
            let size = heading_font_size(*level);
            measure_prepared(
                content,
                inner_w,
                size,
                TextWeight::SemiBold,
                Some(size + 5.0),
                locale,
            )
            .max(18.0)
        }
        NoteLineKind::Paragraph { content, .. } => measure_prepared(
            content,
            inner_w,
            NOTE_BODY_SIZE,
            TextWeight::Normal,
            Some(NOTE_BODY_LINE_H),
            locale,
        ),
        NoteLineKind::BulletItem { content } => measure_prepared(
            content,
            (inner_w - NOTE_BULLET_INDENT).max(40.0),
            NOTE_BODY_SIZE,
            TextWeight::Normal,
            Some(NOTE_BODY_LINE_H),
            locale,
        ),
        NoteLineKind::NumberedItem { content, .. } => measure_prepared(
            content,
            (inner_w - NOTE_NUMBER_INDENT).max(40.0),
            NOTE_BODY_SIZE,
            TextWeight::Normal,
            Some(NOTE_BODY_LINE_H),
            locale,
        ),
        NoteLineKind::TableRow { is_header, cells } => {
            let cols = cells.len().max(1);
            let col_w = ((inner_w - (cols - 1) as f32 * 8.0) / cols as f32).max(24.0);
            let weight = if *is_header {
                TextWeight::SemiBold
            } else {
                TextWeight::Normal
            };
            cells
                .iter()
                .map(|c| {
                    measure_prepared(c, col_w, NOTE_CODE_SIZE, weight, Some(16.0), locale)
                })
                .fold(16.0_f32, f32::max)
                + if *is_header { 4.0 } else { 0.0 }
        }
    }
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
        let (sec_lbl, pri_lbl) = self.footer_labels(ctx);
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
            UpdateState::ReadyToInstall
                if self.snapshot.error.is_some() || self.snapshot.error_message.is_some() =>
            {
                ctx.theme.warning_text
            }
            UpdateState::UpToDate | UpdateState::ReadyToInstall | UpdateState::Installing => {
                ctx.theme.success_text
            }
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
            let meta = self.meta_text(rel, ctx);
            let m_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CONTROL,
                TextWeight::SemiBold,
                ctx.locale.code(),
            )
            .with_tabular(true)
            .with_ellipsis(true);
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
            let view_full_hovered =
                self.hovered_id.as_deref() == Some("Update.BtnViewFullNotes");
            let view_full_label = ctx.tr(StringKey::Update_View_Full_Notes);
            canvas.draw_text(
                view_full_label,
                l.view_full_btn,
                &link_fmt,
                ctx.theme.accent,
                None,
            )?;
            if view_full_hovered {
                let text_w = canvas
                    .text_cache_mut()
                    .measure_text(
                        view_full_label,
                        &link_fmt,
                        l.view_full_btn.width,
                        l.view_full_btn.height,
                        None,
                    )?
                    .width
                    .min(l.view_full_btn.width);
                canvas.fill_rect(
                    DipRect::new(
                        l.view_full_btn.right() - text_w,
                        l.view_full_btn.bottom() - 2.0,
                        text_w,
                        1.0,
                    ),
                    ctx.theme.accent,
                )?;
            }
            if !l.notes_lines.is_empty() || !l.link_rects.is_empty() {
                canvas.fill_rect(
                    DipRect::new(
                        l.notes_header.x,
                        l.notes_header_divider_y,
                        l.notes_header.width,
                        1.0,
                    ),
                    ctx.theme.separator,
                )?;
            }
            let body_fmt = note_format(NOTE_BODY_SIZE, TextWeight::Normal, ctx.locale.code());
            let num_fmt = TextFormatKey::new(
                TypographyTokens::FONT_FAMILY,
                TypographyTokens::FONT_SIZE_CAPTION,
                TextWeight::Medium,
                ctx.locale.code(),
            )
            .with_tabular(true)
            .with_align(TextAlign::Trailing, VerticalAlign::Top);
            let bullet_color = ctx.theme.accent.with_alpha(210);
            for line in &l.notes_lines {
                match &line.kind {
                    NoteLineKind::Heading { level, content } => {
                        let size = heading_font_size(*level);
                        let fmt = note_format(size, TextWeight::SemiBold, ctx.locale.code());
                        let spans = content.style_spans(Some(&ctx.theme));
                        canvas.draw_styled_text(
                            &content.text,
                            line.rect,
                            &fmt,
                            ctx.theme.text_primary,
                            &spans,
                            Some(size + 5.0),
                        )?;
                    }
                    NoteLineKind::Paragraph { secondary, content } => {
                        let base = if *secondary {
                            ctx.theme.text_muted
                        } else {
                            ctx.theme.text_secondary
                        };
                        let spans = content.style_spans(Some(&ctx.theme));
                        canvas.draw_styled_text(
                            &content.text,
                            line.rect,
                            &body_fmt,
                            base,
                            &spans,
                            Some(NOTE_BODY_LINE_H),
                        )?;
                    }
                    NoteLineKind::BulletItem { content } => {
                        canvas.fill_rounded_rect(
                            DipRect::new(line.rect.x + 3.5, line.rect.y + 7.0, 4.0, 4.0),
                            2.0,
                            bullet_color,
                        )?;
                        let text_rect = DipRect::new(
                            line.rect.x + NOTE_BULLET_INDENT,
                            line.rect.y,
                            (line.rect.width - NOTE_BULLET_INDENT).max(1.0),
                            line.rect.height,
                        );
                        let spans = content.style_spans(Some(&ctx.theme));
                        canvas.draw_styled_text(
                            &content.text,
                            text_rect,
                            &body_fmt,
                            ctx.theme.text_secondary,
                            &spans,
                            Some(NOTE_BODY_LINE_H),
                        )?;
                    }
                    NoteLineKind::NumberedItem { index, content } => {
                        canvas.draw_text(
                            &format!("{index}."),
                            DipRect::new(line.rect.x, line.rect.y + 1.5, NOTE_NUMBER_GUTTER, 16.0),
                            &num_fmt,
                            ctx.theme.text_muted,
                            None,
                        )?;
                        let text_rect = DipRect::new(
                            line.rect.x + NOTE_NUMBER_INDENT,
                            line.rect.y,
                            (line.rect.width - NOTE_NUMBER_INDENT).max(1.0),
                            line.rect.height,
                        );
                        let spans = content.style_spans(Some(&ctx.theme));
                        canvas.draw_styled_text(
                            &content.text,
                            text_rect,
                            &body_fmt,
                            ctx.theme.text_secondary,
                            &spans,
                            Some(NOTE_BODY_LINE_H),
                        )?;
                    }
                    NoteLineKind::TableRow { is_header, cells } => {
                        let cols = cells.len().max(1);
                        let col_w =
                            ((line.rect.width - (cols - 1) as f32 * 8.0) / cols as f32).max(24.0);
                        let (weight, color) = if *is_header {
                            (TextWeight::SemiBold, ctx.theme.text_primary)
                        } else {
                            (TextWeight::Normal, ctx.theme.text_secondary)
                        };
                        let fmt = note_format(NOTE_CODE_SIZE, weight, ctx.locale.code());
                        for (c_idx, cell) in cells.iter().enumerate() {
                            let cx = line.rect.x + c_idx as f32 * (col_w + 8.0);
                            let spans = cell.style_spans(Some(&ctx.theme));
                            canvas.draw_styled_text(
                                &cell.text,
                                DipRect::new(cx, line.rect.y, col_w, line.rect.height),
                                &fmt,
                                color,
                                &spans,
                                Some(16.0),
                            )?;
                        }
                        if *is_header {
                            canvas.fill_rect(
                                DipRect::new(
                                    line.rect.x,
                                    line.rect.bottom() - 1.0,
                                    line.rect.width,
                                    1.0,
                                ),
                                ctx.theme.separator,
                            )?;
                        }
                    }
                }
            }
            if let Some(div_y) = l.notes_links_divider_y {
                canvas.fill_rect(
                    DipRect::new(l.notes_header.x, div_y, l.notes_header.width, 1.0),
                    ctx.theme.separator,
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
            for (i, link) in l.link_rects.iter().enumerate() {
                let hovered = self
                    .hovered_id
                    .as_deref()
                    .and_then(|id| id.strip_prefix("Update.Link."))
                    .and_then(|rest| rest.parse::<usize>().ok())
                    == Some(i);
                let color = ctx.theme.accent;
                canvas.draw_text(
                    &format!("↗ {}", link.label),
                    link.rect,
                    &row_link_fmt,
                    color,
                    None,
                )?;
                if hovered {
                    canvas.fill_rect(
                        DipRect::new(
                            link.rect.x,
                            link.rect.bottom() - 2.0,
                            link.rect.width,
                            1.0,
                        ),
                        color,
                    )?;
                }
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
            if self.snapshot.state == UpdateState::Downloading {
                let (left_txt, right_txt) = self.progress_text();
                let p_fmt = TextFormatKey::new(
                    TypographyTokens::FONT_FAMILY,
                    TypographyTokens::FONT_SIZE_CAPTION,
                    TextWeight::Normal,
                    ctx.locale.code(),
                )
                .with_tabular(true)
                .with_ellipsis(true);
                let row = DipRect::new(
                    l.progress_bar_rect.x,
                    l.progress_bar_rect.bottom() + 6.0,
                    l.progress_bar_rect.width,
                    18.0,
                );
                let right_w = if right_txt.is_empty() {
                    0.0
                } else {
                    row.width * 0.4
                };
                canvas.draw_text(
                    &left_txt,
                    DipRect::new(row.x, row.y, row.width - right_w, row.height),
                    &p_fmt,
                    ctx.theme.text_secondary,
                    None,
                )?;
                if !right_txt.is_empty() {
                    let r_fmt = p_fmt.with_align(TextAlign::Trailing, VerticalAlign::Center);
                    canvas.draw_text(
                        &right_txt,
                        DipRect::new(row.right() - right_w, row.y, right_w, row.height),
                        &r_fmt,
                        ctx.theme.text_secondary,
                        None,
                    )?;
                }
            }
        }

        canvas.pop_clip();
        let mut sc = self.scroll;
        sc.viewport_height = l.scroll_viewport.height;
        sc.content_height = l.content_height;
        sc.scroll_by(0.0);
        draw_scrollbar_if_needed(canvas, l.scroll_viewport, sc, ctx)?;

        if let Some(fr) = l.footer_rect {
            let (sec_lbl, pri_lbl) = self.footer_labels(ctx);
            let mut buttons = Vec::new();
            if let Some(lbl) = sec_lbl {
                let mut b = Button::new(lbl, ButtonVariant::Standard);
                b.automation_id = "Update.SecondaryAction".to_string();
                b.state = self.state_for("Update.SecondaryAction", true);
                buttons.push(b);
            }
            if let Some(lbl) = pri_lbl {
                let mut b = Button::primary(lbl);
                b.automation_id = "Update.PrimaryAction".to_string();
                b.state = self.state_for("Update.PrimaryAction", true);
                buttons.push(b);
            }
            let footer = WindowFooterSurface { buttons };
            footer.draw(canvas, fr, &ctx.theme, ctx.locale.code())?;
        }
        Ok(())
    }

    fn cancel_pointer(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
    }

    fn handle_pointer_move(&mut self, pt: DipPoint, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        let next = frame
            .hit_control(pt)
            .filter(|c| {
                !matches!(
                    c.kind,
                    preysense_ui::uia::UiaControlKind::ProgressBar
                        | preysense_ui::uia::UiaControlKind::Text
                )
            })
            .map(|c| c.automation_id.clone());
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
        self.action_for(hit.automation_id.as_str(), &l.link_rects)
    }

    fn handle_mouse_wheel(&mut self, pt: DipPoint, delta_notches: f32, ctx: &ViewContext) -> bool {
        let frame = self.build_frame(ctx, ctx.max_work_height_dip);
        frame.scroll_by_wheel(&mut self.scroll, pt, delta_notches)
    }

    fn handle_key_down(&mut self, _key: u16, _ctx: &ViewContext) -> Vec<ViewAction> {
        Vec::new()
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
                .find_control("Update.SecondaryAction")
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
        assert!(frame.find_control("Update.SkipAction").is_none());
        assert_eq!(
            frame.find_control("Update.SecondaryAction").unwrap().name,
            ctx.tr(StringKey::Later)
        );
    }

    fn release() -> UpdateReleaseInfo {
        UpdateReleaseInfo {
            version: ReleaseVersion::parse("4.0.1").unwrap(),
            tag_name: "v4.0.1".to_string(),
            published_at: Some("2026-11-30T12:00:00Z".to_string()),
            html_url: RELEASES_URL.to_string(),
            release_notes: "## Notes\n- Fix".to_string(),
            asset_name: "PreySense.exe".to_string(),
            download_url:
                "https://github.com/hammadzaigham/PreySense/releases/download/v4.0.1/PreySense.exe"
                    .to_string(),
            asset_size_bytes: Some(8 * 1024 * 1024),
            expected_sha256: None,
        }
    }

    #[test]
    fn download_progress_keeps_notes_and_shows_speed_and_eta() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Update,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let mut snap = UpdateSnapshot {
            state: UpdateState::Downloading,
            current_version: "4.0.0".to_string(),
            release: Some(release()),
            bytes_received: 4 * 1024 * 1024,
            total_bytes: Some(8 * 1024 * 1024),
            speed_bytes_per_sec: 2.0 * 1024.0 * 1024.0,
            eta_seconds: Some(2),
            ..Default::default()
        };
        let mut view = UpdateWindowView::new(snap.clone());
        for _ in 0..10 {
            view.set_snapshot(snap.clone());
        }
        assert_eq!(view.notes_render_count, 1);
        assert_eq!(
            view.progress_text(),
            (
                "4.0 MB / 8.0 MB (50%)".to_string(),
                "2.0 MB/s · 2s".to_string()
            )
        );
        let meta = view.meta_text(view.snapshot.release.as_ref().unwrap(), &ctx);
        assert!(meta.starts_with("v4.0.0"));
        assert!(meta.contains("v4.0.1  ·  8.0 MB  ·  "));
        assert_eq!(
            view.action_for("Update.SecondaryAction", &[]),
            vec![ViewAction::UpdateCancel]
        );

        snap.total_bytes = None;
        view.set_snapshot(snap.clone());
        assert_eq!(view.progress_text().0, "4.0 MB");
        let (_, layout) = view.compute_layout(&ctx, 900.0);
        assert_eq!(
            layout.progress_card.unwrap().height,
            SpacingTokens::CARD_PADDING * 2.0 + 30.0
        );

        snap.state = UpdateState::Cancelled;
        view.set_snapshot(snap.clone());
        assert_eq!(
            view.action_for("Update.PrimaryAction", &[]),
            vec![ViewAction::UpdateRetry]
        );

        snap.state = UpdateState::ReadyToInstall;
        snap.error = Some(UpdateError::GameActive);
        view.set_snapshot(snap);
        let (_, title, detail) = view.status_copy(&ctx);
        assert_eq!(title, ctx.tr(StringKey::Update_Failed));
        assert_eq!(detail, ctx.tr(StringKey::Update_Error_GameActive));
        assert_eq!(
            view.action_for("Update.PrimaryAction", &[]),
            vec![ViewAction::UpdateInstallAndRestart]
        );
        assert_eq!(
            view.action_for("Update.SecondaryAction", &[]),
            vec![ViewAction::UpdateLater]
        );
    }

    #[test]
    fn release_notes_preserve_headings_spacing_and_inline_styles() {
        let ctx = ViewContext::new(
            WindowSurfaceId::Update,
            ThemeTokens::default(),
            Locale::EnUs,
        );
        let md = "## Hardware Overlay\n\n- Uses **Settings → Personalization** on startup.\n- Preserves `preysense.json` safely.\n\n## Fans & Cooling\n\n- Software curves reach full speed.\n- Supports [Docs](https://github.com/hammadzaigham/PreySense).";
        let view = UpdateWindowView::new(UpdateSnapshot {
            state: UpdateState::UpdateAvailable,
            current_version: "4.0.0.5".to_string(),
            release: Some(UpdateReleaseInfo {
                version: ReleaseVersion::parse("4.0.0.7").unwrap(),
                tag_name: "v4.0.0.7".to_string(),
                published_at: Some("2026-12-29T17:20:00Z".to_string()),
                html_url: RELEASES_URL.to_string(),
                release_notes: md.to_string(),
                asset_name: "PreySense.exe".to_string(),
                download_url: "https://github.com/hammadzaigham/PreySense/releases/download/v4.0.0.7/PreySense.exe".to_string(),
                asset_size_bytes: Some(8_600_000),
                expected_sha256: None,
            }),
            ..Default::default()
        });
        let (_, layout) = view.compute_layout(&ctx, 1000.0);
        assert_eq!(layout.notes_lines.len(), 6);
        assert!(matches!(
            layout.notes_lines[0].kind,
            NoteLineKind::Heading { level: 2, .. }
        ));
        assert_eq!(layout.notes_lines[0].top_gap, 0.0);
        assert_eq!(layout.notes_lines[1].top_gap, NOTE_HEADING_BOTTOM_GAP);
        assert_eq!(layout.notes_lines[2].top_gap, NOTE_LIST_ITEM_GAP);
        assert_eq!(layout.notes_lines[3].top_gap, NOTE_HEADING_TOP_GAP);
        assert!(layout.notes_links_divider_y.is_some());

        if let NoteLineKind::BulletItem { content } = &layout.notes_lines[1].kind {
            assert!(content.runs.iter().any(|r| r.role == SpanRole::Bold));
        } else {
            panic!("expected bullet item");
        }
        if let NoteLineKind::BulletItem { content } = &layout.notes_lines[2].kind {
            assert!(content.runs.iter().any(|r| r.role == SpanRole::Code));
        } else {
            panic!("expected bullet item");
        }
    }
}
