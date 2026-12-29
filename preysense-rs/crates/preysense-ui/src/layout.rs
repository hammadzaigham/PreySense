//! Retained-mode node tree with measure / arrange / dirty-skip / hit-test,
//! single-pass `SizeToContent="Height"` clamping, and whole-row virtualized grid math.

use std::collections::HashMap;
use std::ops::Range;

use crate::dpi::{
    DipPoint, DipRect, DipSize, DpiScale, PxRect, Thickness, WORK_AREA_MARGIN_DIP,
    work_area_max_dip,
};
use crate::theme::SpacingTokens;

/// Stable node handle inside a `LayoutTree`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub u64);

/// Dirty bits propagated up to root so unchanged subtrees are skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirtyFlags(pub u8);

impl DirtyFlags {
    pub const NONE: Self = Self(0);
    pub const MEASURE: Self = Self(1 << 0);
    pub const ARRANGE: Self = Self(1 << 1);
    pub const PAINT: Self = Self(1 << 2);
    pub const SUBTREE_MEASURE: Self = Self(1 << 3);
    pub const SUBTREE_ARRANGE: Self = Self(1 << 4);
    pub const SUBTREE_PAINT: Self = Self(1 << 5);
    pub const ALL: Self = Self(Self::MEASURE.0 | Self::ARRANGE.0 | Self::PAINT.0);

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub const fn needs_measure(self) -> bool {
        (self.0 & (Self::MEASURE.0 | Self::SUBTREE_MEASURE.0)) != 0
    }

    pub const fn needs_arrange(self) -> bool {
        (self.0 & (Self::ARRANGE.0 | Self::SUBTREE_ARRANGE.0)) != 0
    }

    pub const fn needs_paint(self) -> bool {
        (self.0 & (Self::PAINT.0 | Self::SUBTREE_PAINT.0)) != 0
    }
}

/// Measure constraints (DIPs). `f32::INFINITY` indicates unconstrained.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutConstraints {
    pub min_width: f32,
    pub max_width: f32,
    pub min_height: f32,
    pub max_height: f32,
}

impl LayoutConstraints {
    pub const fn tight(size: DipSize) -> Self {
        Self {
            min_width: size.width,
            max_width: size.width,
            min_height: size.height,
            max_height: size.height,
        }
    }

    pub const fn loose(max_width: f32, max_height: f32) -> Self {
        Self {
            min_width: 0.0,
            max_width,
            min_height: 0.0,
            max_height,
        }
    }

    pub const fn fixed_width(width: f32, max_height: f32) -> Self {
        Self {
            min_width: width,
            max_width: width,
            min_height: 0.0,
            max_height,
        }
    }

    pub fn constrain(self, size: DipSize) -> DipSize {
        let w = size.width.clamp(
            self.min_width.max(0.0),
            self.max_width.max(self.min_width.max(0.0)),
        );
        let h = size.height.clamp(
            self.min_height.max(0.0),
            self.max_height.max(self.min_height.max(0.0)),
        );
        DipSize::new(w, h)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Axis {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Stretch,
    Start,
    Center,
    End,
}

/// Container layout algorithm tailored to PreySense's 23 windows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LayoutKind {
    Leaf,
    Stack {
        axis: Axis,
        gap: f32,
    },
    Flex {
        axis: Axis,
        gap: f32,
        cross_align: Align,
    },
    Grid {
        columns: usize,
        col_gap: f32,
        row_gap: f32,
    },
    Overlay,
    ScrollViewport {
        scroll_y: f32,
        content_height: f32,
    },
}

/// Per-node sizing and visual hints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeStyle {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub min_width: f32,
    pub max_width: f32,
    pub min_height: f32,
    pub max_height: f32,
    pub margin: Thickness,
    pub padding: Thickness,
    pub h_align: Align,
    pub v_align: Align,
    pub flex_grow: f32,
    /// Collapsed nodes consume zero space and skip painting/hit-testing while preserving state.
    pub collapsed: bool,
    pub clip_to_bounds: bool,
    pub corner_radius: f32,
}

impl Default for NodeStyle {
    fn default() -> Self {
        Self {
            width: None,
            height: None,
            min_width: 0.0,
            max_width: f32::INFINITY,
            min_height: 0.0,
            max_height: f32::INFINITY,
            margin: Thickness::ZERO,
            padding: Thickness::ZERO,
            h_align: Align::Stretch,
            v_align: Align::Stretch,
            flex_grow: 0.0,
            collapsed: false,
            clip_to_bounds: false,
            corner_radius: 0.0,
        }
    }
}

/// Single retained-mode UI tree node.
#[derive(Debug, Clone)]
pub struct LayoutNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub kind: LayoutKind,
    pub style: NodeStyle,
    pub dirty: DirtyFlags,
    pub cached_constraint: Option<LayoutConstraints>,
    pub desired_size: DipSize,
    pub arranged_rect: DipRect,
    pub hit_testable: bool,
    pub z_index: i32,
    pub automation_id: String,
    pub paint_tag: u32,
}

/// Counters proving unchanged subtrees skip measure/arrange passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LayoutStats {
    pub measure_visits: usize,
    pub measure_skips: usize,
    pub arrange_visits: usize,
    pub arrange_skips: usize,
}

/// Retained-mode layout tree.
#[derive(Debug, Default)]
pub struct LayoutTree {
    nodes: HashMap<NodeId, LayoutNode>,
    root: Option<NodeId>,
    next_id: u64,
    any_dirty: bool,
    scratch_children: Vec<NodeId>,
    scratch_flex_measure: Vec<(NodeId, f32)>,
    scratch_flex_arrange: Vec<(NodeId, f32, DipSize)>,
    scratch_grid_row: Vec<(NodeId, f32)>,
    pub stats: LayoutStats,
}

impl LayoutTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn insert(&mut self, parent: Option<NodeId>, kind: LayoutKind, style: NodeStyle) -> NodeId {
        self.next_id += 1;
        let id = NodeId(self.next_id);
        let node = LayoutNode {
            id,
            parent,
            children: Vec::new(),
            kind,
            style,
            dirty: DirtyFlags::ALL,
            cached_constraint: None,
            desired_size: DipSize::ZERO,
            arranged_rect: DipRect::ZERO,
            hit_testable: true,
            z_index: 0,
            automation_id: String::new(),
            paint_tag: 0,
        };
        self.nodes.insert(id, node);
        self.any_dirty = true;
        if let Some(pid) = parent {
            if let Some(p) = self.nodes.get_mut(&pid) {
                p.children.push(id);
            }
            self.mark_dirty(pid, DirtyFlags::ALL);
        } else {
            self.root = Some(id);
        }
        id
    }

    pub fn get(&self, id: NodeId) -> Option<&LayoutNode> {
        self.nodes.get(&id)
    }

    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut LayoutNode> {
        let node = self.nodes.get_mut(&id)?;
        self.any_dirty = true;
        Some(node)
    }

    pub fn remove_subtree(&mut self, id: NodeId) {
        let Some(node) = self.nodes.remove(&id) else {
            return;
        };
        if let Some(pid) = node.parent {
            if let Some(p) = self.nodes.get_mut(&pid) {
                p.children.retain(|c| *c != id);
            }
            self.mark_dirty(pid, DirtyFlags::ALL);
        } else if self.root == Some(id) {
            self.root = None;
        }
        let mut stack = node.children;
        while let Some(cid) = stack.pop() {
            if let Some(child) = self.nodes.remove(&cid) {
                stack.extend(child.children);
            }
        }
    }

    pub fn set_collapsed(&mut self, id: NodeId, collapsed: bool) {
        if let Some(node) = self.nodes.get_mut(&id)
            && node.style.collapsed != collapsed
        {
            node.style.collapsed = collapsed;
            let parent = node.parent;
            self.mark_dirty(id, DirtyFlags::ALL);
            if let Some(pid) = parent {
                self.mark_dirty(pid, DirtyFlags::ALL);
            }
        }
    }

    pub fn set_scroll_y(&mut self, id: NodeId, scroll_y: f32) {
        if let Some(node) = self.nodes.get_mut(&id)
            && let LayoutKind::ScrollViewport {
                scroll_y: cur,
                content_height,
            } = node.kind
        {
            let max_scroll = (content_height - node.arranged_rect.height).max(0.0);
            let clamped = scroll_y.clamp(0.0, max_scroll);
            if (clamped - cur).abs() > 0.01 {
                node.kind = LayoutKind::ScrollViewport {
                    scroll_y: clamped,
                    content_height,
                };
                self.mark_dirty(id, DirtyFlags::ARRANGE.union(DirtyFlags::PAINT));
            }
        }
    }

    pub fn mark_dirty(&mut self, id: NodeId, flags: DirtyFlags) {
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        if flags.0 != 0 {
            self.any_dirty = true;
        }
        node.dirty = node.dirty.union(flags);
        let mut bubble = DirtyFlags::NONE;
        if flags.needs_measure() {
            bubble = bubble.union(DirtyFlags::SUBTREE_MEASURE);
        }
        if flags.needs_arrange() {
            bubble = bubble.union(DirtyFlags::SUBTREE_ARRANGE);
        }
        if flags.needs_paint() {
            bubble = bubble.union(DirtyFlags::SUBTREE_PAINT);
        }
        let mut cur = node.parent;
        while let Some(pid) = cur {
            let Some(p) = self.nodes.get_mut(&pid) else {
                break;
            };
            let prev = p.dirty;
            p.dirty = p.dirty.union(bubble);
            if p.dirty == prev {
                break;
            }
            cur = p.parent;
        }
    }

    pub fn reset_stats(&mut self) {
        self.stats = LayoutStats::default();
    }

    /// Runs measure pass starting at `id`, skipping unchanged subtrees.
    pub fn measure<F>(
        &mut self,
        id: NodeId,
        constraints: LayoutConstraints,
        measure_leaf: &mut F,
    ) -> DipSize
    where
        F: FnMut(NodeId, LayoutConstraints) -> DipSize,
    {
        let children_start = self.scratch_children.len();
        let (kind, style) = {
            let Some(node) = self.nodes.get(&id) else {
                return DipSize::ZERO;
            };
            if !node.dirty.needs_measure() && node.cached_constraint == Some(constraints) {
                self.stats.measure_skips += 1;
                return node.desired_size;
            }
            self.stats.measure_visits += 1;
            if node.style.collapsed {
                let n = self.nodes.get_mut(&id).expect("node exists");
                n.desired_size = DipSize::ZERO;
                n.cached_constraint = Some(constraints);
                n.dirty = n
                    .dirty
                    .without(DirtyFlags::MEASURE.union(DirtyFlags::SUBTREE_MEASURE));
                return DipSize::ZERO;
            }
            if !matches!(node.kind, LayoutKind::Leaf) {
                self.scratch_children.extend_from_slice(&node.children);
            }
            (node.kind, node.style)
        };
        let children_end = self.scratch_children.len();

        let m = style.margin;
        let p = style.padding;
        let avail_w = (constraints.max_width - m.horizontal()).max(0.0);
        let avail_h = (constraints.max_height - m.vertical()).max(0.0);
        let outer_w_max = style
            .width
            .unwrap_or(avail_w)
            .min(style.max_width)
            .max(style.min_width);
        let outer_h_max = style
            .height
            .unwrap_or(avail_h)
            .min(style.max_height)
            .max(style.min_height);
        let inner_max_w = (outer_w_max - p.horizontal()).max(0.0);
        let inner_max_h = (outer_h_max - p.vertical()).max(0.0);

        let content_size = match kind {
            LayoutKind::Leaf => {
                let lc = LayoutConstraints::loose(inner_max_w, inner_max_h);
                measure_leaf(id, lc)
            }
            LayoutKind::Stack { axis, gap } => {
                let mut main = 0.0_f32;
                let mut cross = 0.0_f32;
                let mut visible_count = 0usize;
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    if self.nodes.get(&cid).is_some_and(|c| c.style.collapsed) {
                        continue;
                    }
                    let cc = match axis {
                        Axis::Vertical => LayoutConstraints::loose(inner_max_w, f32::INFINITY),
                        Axis::Horizontal => LayoutConstraints::loose(f32::INFINITY, inner_max_h),
                    };
                    let sz = self.measure(cid, cc, measure_leaf);
                    match axis {
                        Axis::Vertical => {
                            main += sz.height;
                            cross = cross.max(sz.width);
                        }
                        Axis::Horizontal => {
                            main += sz.width;
                            cross = cross.max(sz.height);
                        }
                    }
                    visible_count += 1;
                }
                if visible_count > 1 {
                    main += gap * (visible_count - 1) as f32;
                }
                match axis {
                    Axis::Vertical => DipSize::new(cross, main),
                    Axis::Horizontal => DipSize::new(main, cross),
                }
            }
            LayoutKind::Flex { axis, gap, .. } => {
                let mut fixed_main = 0.0_f32;
                let mut total_grow = 0.0_f32;
                let mut cross = 0.0_f32;
                let flex_start = self.scratch_flex_measure.len();
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    let Some(c) = self.nodes.get(&cid) else {
                        continue;
                    };
                    if c.style.collapsed {
                        continue;
                    }
                    let grow = c.style.flex_grow;
                    self.scratch_flex_measure.push((cid, grow));
                    if grow > 0.0 {
                        total_grow += grow;
                    } else {
                        let cc = match axis {
                            Axis::Horizontal => {
                                LayoutConstraints::loose(f32::INFINITY, inner_max_h)
                            }
                            Axis::Vertical => LayoutConstraints::loose(inner_max_w, f32::INFINITY),
                        };
                        let sz = self.measure(cid, cc, measure_leaf);
                        match axis {
                            Axis::Horizontal => {
                                fixed_main += sz.width;
                                cross = cross.max(sz.height);
                            }
                            Axis::Vertical => {
                                fixed_main += sz.height;
                                cross = cross.max(sz.width);
                            }
                        }
                    }
                }
                let flex_end = self.scratch_flex_measure.len();
                let visible_len = flex_end - flex_start;
                let gap_total = if visible_len > 1 {
                    gap * (visible_len - 1) as f32
                } else {
                    0.0
                };
                let avail_main = match axis {
                    Axis::Horizontal => inner_max_w,
                    Axis::Vertical => inner_max_h,
                };
                let remaining = (avail_main - fixed_main - gap_total).max(0.0);
                let mut grow_main = 0.0_f32;
                for idx in flex_start..flex_end {
                    let (cid, grow) = self.scratch_flex_measure[idx];
                    if grow <= 0.0 {
                        continue;
                    }
                    let share = if remaining.is_finite() && total_grow > 0.0 {
                        remaining * (grow / total_grow)
                    } else {
                        0.0
                    };
                    let cc = match axis {
                        Axis::Horizontal => LayoutConstraints::fixed_width(share, inner_max_h),
                        Axis::Vertical => LayoutConstraints::loose(inner_max_w, share),
                    };
                    let sz = self.measure(cid, cc, measure_leaf);
                    match axis {
                        Axis::Horizontal => {
                            grow_main += share.max(sz.width);
                            cross = cross.max(sz.height);
                        }
                        Axis::Vertical => {
                            grow_main += share.max(sz.height);
                            cross = cross.max(sz.width);
                        }
                    }
                }
                self.scratch_flex_measure.truncate(flex_start);
                let total_main = fixed_main + grow_main + gap_total;
                match axis {
                    Axis::Horizontal => DipSize::new(total_main, cross),
                    Axis::Vertical => DipSize::new(cross, total_main),
                }
            }
            LayoutKind::Grid {
                columns,
                col_gap,
                row_gap,
            } => {
                let cols = columns.max(1);
                let total_col_gap = col_gap * (cols - 1) as f32;
                let cell_w = ((inner_max_w - total_col_gap) / cols as f32).max(0.0);
                let mut row_h = 0.0_f32;
                let mut total_h = 0.0_f32;
                let mut col_idx = 0usize;
                let mut row_count = 0usize;
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    if self.nodes.get(&cid).is_some_and(|c| c.style.collapsed) {
                        continue;
                    }
                    let cc = LayoutConstraints::fixed_width(cell_w, f32::INFINITY);
                    let sz = self.measure(cid, cc, measure_leaf);
                    row_h = row_h.max(sz.height);
                    col_idx += 1;
                    if col_idx == cols {
                        total_h += row_h;
                        row_h = 0.0;
                        col_idx = 0;
                        row_count += 1;
                    }
                }
                if col_idx > 0 {
                    total_h += row_h;
                    row_count += 1;
                }
                if row_count > 1 {
                    total_h += row_gap * (row_count - 1) as f32;
                }
                DipSize::new(inner_max_w, total_h)
            }
            LayoutKind::Overlay => {
                let mut max_w = 0.0_f32;
                let mut max_h = 0.0_f32;
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    if self.nodes.get(&cid).is_some_and(|c| c.style.collapsed) {
                        continue;
                    }
                    let sz = self.measure(
                        cid,
                        LayoutConstraints::loose(inner_max_w, inner_max_h),
                        measure_leaf,
                    );
                    max_w = max_w.max(sz.width);
                    max_h = max_h.max(sz.height);
                }
                DipSize::new(max_w, max_h)
            }
            LayoutKind::ScrollViewport { scroll_y, .. } => {
                let mut content_h = 0.0_f32;
                let mut max_w = 0.0_f32;
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    if self.nodes.get(&cid).is_some_and(|c| c.style.collapsed) {
                        continue;
                    }
                    let sz = self.measure(
                        cid,
                        LayoutConstraints::fixed_width(inner_max_w, f32::INFINITY),
                        measure_leaf,
                    );
                    max_w = max_w.max(sz.width);
                    content_h = content_h.max(sz.height);
                }
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.kind = LayoutKind::ScrollViewport {
                        scroll_y,
                        content_height: content_h,
                    };
                }
                DipSize::new(max_w, content_h.min(inner_max_h))
            }
        };
        self.scratch_children.truncate(children_start);

        let box_w = style
            .width
            .unwrap_or(content_size.width + p.horizontal())
            .clamp(style.min_width, style.max_width);
        let box_h = style
            .height
            .unwrap_or(content_size.height + p.vertical())
            .clamp(style.min_height, style.max_height);

        let desired =
            constraints.constrain(DipSize::new(box_w + m.horizontal(), box_h + m.vertical()));

        if let Some(n) = self.nodes.get_mut(&id) {
            n.desired_size = desired;
            n.cached_constraint = Some(constraints);
            n.dirty = n
                .dirty
                .without(DirtyFlags::MEASURE.union(DirtyFlags::SUBTREE_MEASURE));
            n.dirty = n.dirty.union(DirtyFlags::ARRANGE);
            self.any_dirty = true;
        }
        desired
    }

    /// Runs arrange pass starting at `id`, skipping unchanged subtrees.
    pub fn arrange(&mut self, id: NodeId, rect: DipRect) {
        let children_start = self.scratch_children.len();
        let (kind, style) = {
            let Some(node) = self.nodes.get(&id) else {
                return;
            };
            if !node.dirty.needs_arrange() && node.arranged_rect == rect {
                self.stats.arrange_skips += 1;
                return;
            }
            self.stats.arrange_visits += 1;
            if node.style.collapsed {
                let n = self.nodes.get_mut(&id).expect("node exists");
                n.arranged_rect = DipRect::ZERO;
                n.dirty = n
                    .dirty
                    .without(DirtyFlags::ARRANGE.union(DirtyFlags::SUBTREE_ARRANGE));
                return;
            }
            if !matches!(node.kind, LayoutKind::Leaf) {
                self.scratch_children.extend_from_slice(&node.children);
            }
            (node.kind, node.style)
        };
        let children_end = self.scratch_children.len();

        let border_rect = rect.inset(style.margin);
        let inner = border_rect.inset(style.padding);

        if let Some(n) = self.nodes.get_mut(&id) {
            n.arranged_rect = border_rect;
            n.dirty = n
                .dirty
                .without(DirtyFlags::ARRANGE.union(DirtyFlags::SUBTREE_ARRANGE))
                .union(DirtyFlags::PAINT);
            self.any_dirty = true;
        }

        match kind {
            LayoutKind::Leaf => {}
            LayoutKind::Stack { axis, gap } => {
                let mut offset = 0.0_f32;
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    let Some(c) = self.nodes.get(&cid) else {
                        continue;
                    };
                    if c.style.collapsed {
                        self.arrange(cid, DipRect::ZERO);
                        continue;
                    }
                    let ds = c.desired_size;
                    let child_rect = match axis {
                        Axis::Vertical => {
                            let h = ds.height;
                            let r = DipRect::new(inner.x, inner.y + offset, inner.width, h);
                            offset += h + gap;
                            r
                        }
                        Axis::Horizontal => {
                            let w = ds.width;
                            let r = DipRect::new(inner.x + offset, inner.y, w, inner.height);
                            offset += w + gap;
                            r
                        }
                    };
                    self.arrange(cid, child_rect);
                }
            }
            LayoutKind::Flex {
                axis,
                gap,
                cross_align,
            } => {
                let mut fixed_main = 0.0_f32;
                let mut total_grow = 0.0_f32;
                let flex_start = self.scratch_flex_arrange.len();
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    let Some(c) = self.nodes.get(&cid) else {
                        continue;
                    };
                    if c.style.collapsed {
                        self.arrange(cid, DipRect::ZERO);
                        continue;
                    }
                    let grow = c.style.flex_grow;
                    let ds = c.desired_size;
                    self.scratch_flex_arrange.push((cid, grow, ds));
                    if grow > 0.0 {
                        total_grow += grow;
                    } else {
                        fixed_main += match axis {
                            Axis::Horizontal => ds.width,
                            Axis::Vertical => ds.height,
                        };
                    }
                }
                let flex_end = self.scratch_flex_arrange.len();
                let visible_len = flex_end - flex_start;
                let gap_total = if visible_len > 1 {
                    gap * (visible_len - 1) as f32
                } else {
                    0.0
                };
                let avail_main = match axis {
                    Axis::Horizontal => inner.width,
                    Axis::Vertical => inner.height,
                };
                let rem = (avail_main - fixed_main - gap_total).max(0.0);
                let mut cursor = 0.0_f32;
                for idx in flex_start..flex_end {
                    let (cid, grow, ds) = self.scratch_flex_arrange[idx];
                    let main_len = if grow > 0.0 && total_grow > 0.0 {
                        rem * (grow / total_grow)
                    } else {
                        match axis {
                            Axis::Horizontal => ds.width,
                            Axis::Vertical => ds.height,
                        }
                    };
                    let child_rect = match axis {
                        Axis::Horizontal => {
                            let (y, h) = align_span(inner.y, inner.height, ds.height, cross_align);
                            DipRect::new(inner.x + cursor, y, main_len, h)
                        }
                        Axis::Vertical => {
                            let (x, w) = align_span(inner.x, inner.width, ds.width, cross_align);
                            DipRect::new(x, inner.y + cursor, w, main_len)
                        }
                    };
                    cursor += main_len + gap;
                    self.arrange(cid, child_rect);
                }
                self.scratch_flex_arrange.truncate(flex_start);
            }
            LayoutKind::Grid {
                columns,
                col_gap,
                row_gap,
            } => {
                let cols = columns.max(1);
                let total_col_gap = col_gap * (cols - 1) as f32;
                let cell_w = ((inner.width - total_col_gap) / cols as f32).max(0.0);
                let grid_start = self.scratch_grid_row.len();
                let mut y = inner.y;
                let flush_row = |tree: &mut Self, y_pos: &mut f32| {
                    let grid_end = tree.scratch_grid_row.len();
                    if grid_end == grid_start {
                        return;
                    }
                    let row_h = tree.scratch_grid_row[grid_start..grid_end]
                        .iter()
                        .map(|(_, h)| *h)
                        .fold(0.0_f32, f32::max);
                    for (col, idx) in (grid_start..grid_end).enumerate() {
                        let cid = tree.scratch_grid_row[idx].0;
                        let x = inner.x + col as f32 * (cell_w + col_gap);
                        tree.arrange(cid, DipRect::new(x, *y_pos, cell_w, row_h));
                    }
                    *y_pos += row_h + row_gap;
                    tree.scratch_grid_row.truncate(grid_start);
                };
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    let Some(c) = self.nodes.get(&cid) else {
                        continue;
                    };
                    if c.style.collapsed {
                        self.arrange(cid, DipRect::ZERO);
                        continue;
                    }
                    let h = c.desired_size.height;
                    self.scratch_grid_row.push((cid, h));
                    if self.scratch_grid_row.len() - grid_start == cols {
                        flush_row(self, &mut y);
                    }
                }
                flush_row(self, &mut y);
            }
            LayoutKind::Overlay => {
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    let Some(c) = self.nodes.get(&cid) else {
                        continue;
                    };
                    if c.style.collapsed {
                        self.arrange(cid, DipRect::ZERO);
                        continue;
                    }
                    let (x, w) =
                        align_span(inner.x, inner.width, c.desired_size.width, c.style.h_align);
                    let (y, h) = align_span(
                        inner.y,
                        inner.height,
                        c.desired_size.height,
                        c.style.v_align,
                    );
                    self.arrange(cid, DipRect::new(x, y, w, h));
                }
            }
            LayoutKind::ScrollViewport {
                scroll_y,
                content_height,
            } => {
                for idx in children_start..children_end {
                    let cid = self.scratch_children[idx];
                    let Some(c) = self.nodes.get(&cid) else {
                        continue;
                    };
                    if c.style.collapsed {
                        self.arrange(cid, DipRect::ZERO);
                        continue;
                    }
                    let ch = content_height.max(c.desired_size.height);
                    self.arrange(
                        cid,
                        DipRect::new(inner.x, inner.y - scroll_y, inner.width, ch),
                    );
                }
            }
        }
        self.scratch_children.truncate(children_start);
    }

    /// Single-pass `SizeToContent="Height"` measurement clamped to monitor work area
    /// before calling `ShowWindow` (zero post-open resize jump).
    pub fn measure_size_to_content_height<F>(
        &mut self,
        fixed_width_dip: f32,
        work_area: PxRect,
        dpi: DpiScale,
        measure_leaf: &mut F,
    ) -> DipSize
    where
        F: FnMut(NodeId, LayoutConstraints) -> DipSize,
    {
        let Some(root) = self.root else {
            return DipSize::ZERO;
        };
        let max_dip = work_area_max_dip(work_area, dpi, WORK_AREA_MARGIN_DIP);
        let width = fixed_width_dip.min(max_dip.width).max(1.0);
        let desired = self.measure(
            root,
            LayoutConstraints::fixed_width(width, f32::INFINITY),
            measure_leaf,
        );
        let height = desired.height.min(max_dip.height).max(1.0);
        let final_size = DipSize::new(width, height).rounded();
        self.arrange(
            root,
            DipRect::new(0.0, 0.0, final_size.width, final_size.height),
        );
        final_size
    }

    /// Collects bounding rectangles needing repaint (for `InvalidateRect`).
    pub fn collect_dirty_paint_rects(&self) -> Vec<DipRect> {
        let mut rects = Vec::new();
        let Some(root) = self.root else { return rects };
        self.collect_dirty_inner(root, None, &mut rects);
        rects
    }

    fn collect_dirty_inner(&self, id: NodeId, clip: Option<DipRect>, out: &mut Vec<DipRect>) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        if !node.dirty.needs_paint() || node.style.collapsed {
            return;
        }
        let next_clip = if node.style.clip_to_bounds {
            match clip {
                Some(c) => c.intersect(node.arranged_rect),
                None => Some(node.arranged_rect),
            }
        } else {
            clip
        };
        if node.dirty.contains(DirtyFlags::PAINT) && !node.arranged_rect.is_empty() {
            let r = match next_clip {
                Some(c) => node.arranged_rect.intersect(c),
                None => Some(node.arranged_rect),
            };
            if let Some(vis) = r {
                out.push(vis);
            }
        }
        for &cid in &node.children {
            self.collect_dirty_inner(cid, next_clip, out);
        }
    }

    pub fn clear_dirty_flags(&mut self) {
        if !self.any_dirty {
            return;
        }
        for node in self.nodes.values_mut() {
            node.dirty = DirtyFlags::NONE;
        }
        self.any_dirty = false;
    }

    /// Reverse paint-order hit-test respecting `collapsed`, `hit_testable`, `z_index`,
    /// and scroll/clip bounds.
    pub fn hit_test(&self, pt: DipPoint) -> Option<NodeId> {
        let root = self.root?;
        self.hit_test_node(root, pt, None)
    }

    fn hit_test_node(&self, id: NodeId, pt: DipPoint, clip: Option<DipRect>) -> Option<NodeId> {
        let node = self.nodes.get(&id)?;
        if node.style.collapsed || !node.arranged_rect.contains(pt) {
            return None;
        }
        if let Some(c) = clip
            && !c.contains(pt)
        {
            return None;
        }
        let next_clip = if node.style.clip_to_bounds
            || matches!(node.kind, LayoutKind::ScrollViewport { .. })
        {
            match clip {
                Some(c) => Some(c.intersect(node.arranged_rect)?),
                None => Some(node.arranged_rect),
            }
        } else {
            clip
        };

        // Check children in reverse draw order (highest z_index / last child wins).
        // Avoid allocating/sorting when children are already ordered by z_index (common case).
        let already_sorted = node.children.windows(2).all(|pair| {
            let z0 = self.nodes.get(&pair[0]).map_or(0, |c| c.z_index);
            let z1 = self.nodes.get(&pair[1]).map_or(0, |c| c.z_index);
            z0 <= z1
        });
        if already_sorted {
            for &cid in node.children.iter().rev() {
                if let Some(hit) = self.hit_test_node(cid, pt, next_clip) {
                    return Some(hit);
                }
            }
        } else {
            let mut order: Vec<NodeId> = node.children.clone();
            order.sort_by_key(|cid| self.nodes.get(cid).map_or(0, |c| c.z_index));
            for cid in order.into_iter().rev() {
                if let Some(hit) = self.hit_test_node(cid, pt, next_clip) {
                    return Some(hit);
                }
            }
        }

        if node.hit_testable { Some(id) } else { None }
    }
}

fn align_span(origin: f32, avail: f32, desired: f32, align: Align) -> (f32, f32) {
    match align {
        Align::Stretch => (origin, avail),
        Align::Start => (origin, desired.min(avail)),
        Align::Center => {
            let len = desired.min(avail);
            (origin + (avail - len) * 0.5, len)
        }
        Align::End => {
            let len = desired.min(avail);
            (origin + (avail - len), len)
        }
    }
}

/// Whole-row virtualized portrait grid math for Games (5-col) and Game Launcher (3-col).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VirtualGridLayout {
    pub columns: usize,
    pub card_width: f32,
    pub card_height: f32,
    pub gap: f32,
    pub center_incomplete_rows: bool,
    pub max_target_rows: usize,
}

impl VirtualGridLayout {
    /// Games library: 920 DIP wide, 5 columns, 165×248 2:3 cards, 12 gap, 3 complete rows target.
    pub const GAMES_LIBRARY: Self = Self {
        columns: 5,
        card_width: SpacingTokens::PORTRAIT_CARD_WIDTH,
        card_height: SpacingTokens::PORTRAIT_CARD_HEIGHT,
        gap: SpacingTokens::GAME_GRID_GAP,
        center_incomplete_rows: false,
        max_target_rows: 3,
    };

    /// Game Launcher: 560 DIP wide, 3 columns, 165×248 2:3 cards, 12 gap, up to 2 complete rows, centered incomplete rows.
    pub const GAME_LAUNCHER: Self = Self {
        columns: 3,
        card_width: SpacingTokens::PORTRAIT_CARD_WIDTH,
        card_height: SpacingTokens::PORTRAIT_CARD_HEIGHT,
        gap: SpacingTokens::GAME_GRID_GAP,
        center_incomplete_rows: true,
        max_target_rows: 2,
    };

    /// Total height of one row slot including the trailing gap (Launcher-matched geometry so
    /// viewport ends inside the gap and a partial cover never peeks).
    pub fn row_pitch(self) -> f32 {
        self.card_height + self.gap
    }

    pub fn grid_content_width(self) -> f32 {
        let c = self.columns.max(1) as f32;
        c * self.card_width + (c - 1.0) * self.gap
    }

    pub fn total_rows(self, item_count: usize) -> usize {
        if item_count == 0 {
            return 0;
        }
        item_count.div_ceil(self.columns.max(1))
    }

    /// Computes how many complete rows fit within `available_height_dip` (at least 1 when non-empty).
    pub fn fit_complete_rows(self, available_height_dip: f32, total_rows: usize) -> usize {
        if total_rows == 0 {
            return 0;
        }
        let max_by_height = ((available_height_dip + self.gap) / self.row_pitch()).floor() as usize;
        max_by_height
            .max(1)
            .min(self.max_target_rows)
            .min(total_rows)
    }

    /// Exact viewport height ending cleanly after `visible_rows` complete rows (no peeking cover).
    pub fn viewport_height_for_rows(self, visible_rows: usize) -> f32 {
        if visible_rows == 0 {
            return 0.0;
        }
        visible_rows as f32 * self.card_height + (visible_rows - 1) as f32 * self.gap
    }

    /// Half-open range of realized row indices `[start_row..end_row)`.
    pub fn visible_row_range(
        self,
        scroll_row: usize,
        viewport_rows: usize,
        total_rows: usize,
    ) -> Range<usize> {
        if total_rows == 0 || viewport_rows == 0 {
            return 0..0;
        }
        let max_scroll = total_rows.saturating_sub(viewport_rows);
        let start = scroll_row.min(max_scroll);
        let end = (start + viewport_rows).min(total_rows);
        start..end
    }

    /// Computes the exact DIP slot rect for `item_index` relative to grid origin `(0, 0)`
    /// given `scroll_row`.
    pub fn slot_rect(self, item_index: usize, total_items: usize, scroll_row: usize) -> DipRect {
        let cols = self.columns.max(1);
        let row = item_index / cols;
        let col = item_index % cols;
        let items_in_row = (total_items.saturating_sub(row * cols)).min(cols);
        let row_offset_x = if self.center_incomplete_rows && items_in_row < cols {
            let full_w = self.grid_content_width();
            let row_w = items_in_row as f32 * self.card_width
                + (items_in_row.saturating_sub(1)) as f32 * self.gap;
            (full_w - row_w) * 0.5
        } else {
            0.0
        };
        let x = row_offset_x + col as f32 * (self.card_width + self.gap);
        let y = (row as f32 - scroll_row as f32) * self.row_pitch();
        DipRect::new(x, y, self.card_width, self.card_height)
    }

    /// Whole-row vertical scroll clamping (matching `GameRowScrollViewer`).
    pub fn scroll_by_wheel(
        self,
        current_row: usize,
        wheel_notches: i32,
        viewport_rows: usize,
        total_rows: usize,
    ) -> usize {
        let max_scroll = total_rows.saturating_sub(viewport_rows);
        let next = current_row as i64 - wheel_notches as i64;
        next.clamp(0, max_scroll as i64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_subtree_skips_measure_and_arrange() {
        let mut tree = LayoutTree::new();
        let root = tree.insert(
            None,
            LayoutKind::Stack {
                axis: Axis::Vertical,
                gap: 8.0,
            },
            NodeStyle::default(),
        );
        let a = tree.insert(
            root.into(),
            LayoutKind::Leaf,
            NodeStyle {
                height: Some(34.0),
                ..Default::default()
            },
        );
        let b = tree.insert(
            root.into(),
            LayoutKind::Leaf,
            NodeStyle {
                height: Some(34.0),
                ..Default::default()
            },
        );

        let mut leaf = |_id, _c: LayoutConstraints| DipSize::new(200.0, 34.0);
        let c = LayoutConstraints::fixed_width(400.0, f32::INFINITY);
        let sz = tree.measure(root, c, &mut leaf);
        assert_eq!(sz, DipSize::new(400.0, 76.0));
        tree.arrange(root, DipRect::new(0.0, 0.0, 400.0, 76.0));
        tree.clear_dirty_flags();
        tree.reset_stats();

        // Re-running with zero dirt skips root and both children immediately.
        let _ = tree.measure(root, c, &mut leaf);
        tree.arrange(root, DipRect::new(0.0, 0.0, 400.0, 76.0));
        assert_eq!(tree.stats.measure_visits, 0);
        assert_eq!(tree.stats.measure_skips, 1);
        assert_eq!(tree.stats.arrange_visits, 0);
        assert_eq!(tree.stats.arrange_skips, 1);

        // Dirtying only `a` skips `b` on measure.
        tree.mark_dirty(a, DirtyFlags::MEASURE);
        let _ = tree.measure(root, c, &mut leaf);
        assert!(tree.stats.measure_skips >= 1);
        assert_eq!(tree.get(b).unwrap().desired_size.height, 34.0);
    }

    #[test]
    fn collapsed_node_takes_zero_space_and_is_not_hit_testable() {
        let mut tree = LayoutTree::new();
        let root = tree.insert(
            None,
            LayoutKind::Stack {
                axis: Axis::Vertical,
                gap: 10.0,
            },
            NodeStyle::default(),
        );
        let _header = tree.insert(
            root.into(),
            LayoutKind::Leaf,
            NodeStyle {
                height: Some(30.0),
                ..Default::default()
            },
        );
        let body = tree.insert(
            root.into(),
            LayoutKind::Leaf,
            NodeStyle {
                height: Some(120.0),
                ..Default::default()
            },
        );

        let mut leaf = |_id, c: LayoutConstraints| DipSize::new(c.max_width, 50.0);
        tree.set_collapsed(body, true);
        let sz = tree.measure(
            root,
            LayoutConstraints::fixed_width(300.0, f32::INFINITY),
            &mut leaf,
        );
        assert_eq!(sz.height, 30.0);
        tree.arrange(root, DipRect::new(0.0, 0.0, 300.0, 30.0));
        assert_eq!(tree.get(body).unwrap().arranged_rect, DipRect::ZERO);
        assert_ne!(tree.hit_test(DipPoint::new(10.0, 10.0)), Some(body));
    }

    #[test]
    fn size_to_content_height_clamps_to_monitor_work_area() {
        let mut tree = LayoutTree::new();
        let root = tree.insert(
            None,
            LayoutKind::Stack {
                axis: Axis::Vertical,
                gap: 0.0,
            },
            NodeStyle::default(),
        );
        for _ in 0..20 {
            tree.insert(
                root.into(),
                LayoutKind::Leaf,
                NodeStyle {
                    height: Some(60.0),
                    ..Default::default()
                },
            );
        }
        let work = PxRect::new(0, 0, 1920, 720);
        let dpi = DpiScale::uniform(120); // 125% -> 576 DIP height - 16 = 560 DIP
        let mut leaf = |_id, c: LayoutConstraints| DipSize::new(c.max_width, 60.0);
        let size = tree.measure_size_to_content_height(600.0, work, dpi, &mut leaf);
        assert_eq!(size.width, 600.0);
        assert_eq!(size.height, 560.0);
    }

    #[test]
    fn hit_test_respects_z_index_and_overlay_order() {
        let mut tree = LayoutTree::new();
        let root = tree.insert(None, LayoutKind::Overlay, NodeStyle::default());
        let back = tree.insert(root.into(), LayoutKind::Leaf, NodeStyle::default());
        let front = tree.insert(root.into(), LayoutKind::Leaf, NodeStyle::default());
        tree.get_mut(back).unwrap().z_index = 10;
        tree.get_mut(front).unwrap().z_index = 1;
        let mut leaf = |_id, _c: LayoutConstraints| DipSize::new(100.0, 100.0);
        tree.measure(
            root,
            LayoutConstraints::tight(DipSize::new(100.0, 100.0)),
            &mut leaf,
        );
        tree.arrange(root, DipRect::new(0.0, 0.0, 100.0, 100.0));
        assert_eq!(tree.hit_test(DipPoint::new(50.0, 50.0)), Some(back));
    }

    #[test]
    fn virtual_grid_games_library_and_launcher_contracts() {
        let games = VirtualGridLayout::GAMES_LIBRARY;
        assert_eq!(games.total_rows(12), 3);
        assert_eq!(games.total_rows(13), 3);
        assert_eq!(games.total_rows(16), 4);
        assert_eq!(games.fit_complete_rows(1000.0, 4), 3);
        // Smaller work area falls back to 2 complete rows, never clipping a 3rd.
        assert_eq!(games.fit_complete_rows(600.0, 4), 2);
        assert_eq!(games.viewport_height_for_rows(3), 248.0 * 3.0 + 12.0 * 2.0);
        assert_eq!(games.visible_row_range(0, 3, 5), 0..3);
        assert_eq!(games.visible_row_range(10, 3, 5), 2..5);
        assert_eq!(games.scroll_by_wheel(0, -1, 3, 5), 1);
        assert_eq!(games.scroll_by_wheel(2, 5, 3, 5), 0);

        // Launcher centers incomplete rows (e.g. 1 item in a 3-column row).
        let launcher = VirtualGridLayout::GAME_LAUNCHER;
        let single = launcher.slot_rect(0, 1, 0);
        let full_w = launcher.grid_content_width();
        assert!((single.center_x() - full_w * 0.5).abs() < 0.01);

        // Two items in a 3-column row are symmetrically centered around midpoint.
        let left = launcher.slot_rect(0, 2, 0);
        let right = launcher.slot_rect(1, 2, 0);
        assert!(((left.x + right.right()) * 0.5 - full_w * 0.5).abs() < 0.01);

        // Games library leaves short rows left-aligned keeping column widths.
        let short_games = games.slot_rect(0, 2, 0);
        assert_eq!(short_games.x, 0.0);
        assert_eq!(short_games.width, 165.0);
    }
}
