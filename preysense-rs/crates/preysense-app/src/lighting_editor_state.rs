//! Unified Lighting window state matching `DESIGN.md`:
//! - Primary device tabs: Keyboard, TurboKey, CoverLogo, LightBar.
//! - Secondary workspace tabs: Lighting, EffectGallery (lazy), Animations (lazy).
//! - Frame timeline with undo/redo, duplicate, reorder, and shift-one-key support.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LightingDeviceTab {
    #[default]
    Keyboard,
    TurboKey,
    CoverLogo,
    LightBar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LightingWorkspaceTab {
    #[default]
    Lighting,
    EffectGallery,
    Animations,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LightingTool {
    #[default]
    Paint,
    Erase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimationFrameState {
    pub hold_ms: u32,
    pub fade_ms: u32,
    pub cells: Vec<[u8; 3]>, // RGB per cell (up to 128)
}

impl AnimationFrameState {
    pub fn duplicate_shifted_right(&self, columns: usize) -> Self {
        let len = self.cells.len();
        if len == 0 || columns == 0 {
            return self.clone();
        }
        let rows = len / columns;
        if rows == 0 || rows * columns != len {
            return self.clone();
        }
        // KeyMap cells are column-major: cell = col * rows + row.
        let mut next = vec![[0u8; 3]; len];
        for col in 0..columns.saturating_sub(1) {
            for row in 0..rows {
                next[(col + 1) * rows + row] = self.cells[col * rows + row];
            }
        }
        Self {
            hold_ms: self.hold_ms,
            fade_ms: self.fade_ms,
            cells: next,
        }
    }
}

#[derive(Debug, Clone)]
struct UndoSnapshot {
    frames: Vec<AnimationFrameState>,
    selected_frame: usize,
}

#[derive(Debug)]
pub struct LightingEditorState {
    pub device_tab: LightingDeviceTab,
    pub workspace_tab: LightingWorkspaceTab,
    pub tool: LightingTool,
    pub demo_beat: bool,
    pub gallery_initialized: bool,
    pub animations_initialized: bool,
    pub playing: bool,
    pub frames: Vec<AnimationFrameState>,
    pub selected_frame: usize,
    undo_stack: Vec<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
}

const MAX_UNDO_DEPTH: usize = 64;

impl Default for LightingEditorState {
    fn default() -> Self {
        Self::new()
    }
}

impl LightingEditorState {
    pub const fn new() -> Self {
        Self {
            device_tab: LightingDeviceTab::Keyboard,
            workspace_tab: LightingWorkspaceTab::Lighting,
            tool: LightingTool::Paint,
            demo_beat: false,
            gallery_initialized: false,
            animations_initialized: false,
            playing: false,
            frames: Vec::new(),
            selected_frame: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn select_workspace_tab(&mut self, tab: LightingWorkspaceTab) {
        self.workspace_tab = tab;
        match tab {
            LightingWorkspaceTab::EffectGallery => self.gallery_initialized = true,
            LightingWorkspaceTab::Animations => self.animations_initialized = true,
            LightingWorkspaceTab::Lighting => {}
        }
        if tab != LightingWorkspaceTab::Animations {
            self.playing = false;
        }
    }

    pub fn snapshot_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(UndoSnapshot {
            frames: self.frames.clone(),
            selected_frame: self.selected_frame,
        });
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn clear_history(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn add_frame(&mut self, frame: AnimationFrameState) {
        self.snapshot_undo();
        self.frames.push(frame);
        self.selected_frame = self.frames.len() - 1;
    }

    pub fn insert_frame_after_selected(&mut self, frame: AnimationFrameState) {
        self.snapshot_undo();
        if self.frames.is_empty() {
            self.frames.push(frame);
            self.selected_frame = 0;
        } else {
            let insert_at = (self.selected_frame + 1).min(self.frames.len());
            self.frames.insert(insert_at, frame);
            self.selected_frame = insert_at;
        }
    }

    pub fn duplicate_selected_frame(&mut self, shift_one_key: bool, columns: usize) {
        if self.selected_frame >= self.frames.len() {
            return;
        }
        self.snapshot_undo();
        let copy = if shift_one_key {
            self.frames[self.selected_frame].duplicate_shifted_right(columns)
        } else {
            self.frames[self.selected_frame].clone()
        };
        let insert_at = self.selected_frame + 1;
        self.frames.insert(insert_at, copy);
        self.selected_frame = insert_at;
    }

    pub fn delete_selected_frame(&mut self) {
        if self.selected_frame >= self.frames.len() {
            return;
        }
        self.snapshot_undo();
        self.frames.remove(self.selected_frame);
        if self.frames.is_empty() {
            self.selected_frame = 0;
            self.playing = false;
        } else if self.selected_frame >= self.frames.len() {
            self.selected_frame = self.frames.len() - 1;
        }
    }

    pub fn move_frame(&mut self, from: usize, to: usize) {
        if from >= self.frames.len() || to >= self.frames.len() || from == to {
            return;
        }
        self.snapshot_undo();
        let f = self.frames.remove(from);
        self.frames.insert(to, f);
        self.selected_frame = to;
    }

    pub fn apply_times_to_all_frames(&mut self, hold_ms: u32, fade_ms: u32) {
        if self.frames.is_empty() {
            return;
        }
        self.snapshot_undo();
        for f in &mut self.frames {
            f.hold_ms = hold_ms;
            f.fade_ms = fade_ms;
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let prev_selected = self.selected_frame;
        self.redo_stack.push(UndoSnapshot {
            frames: std::mem::replace(&mut self.frames, prev.frames),
            selected_frame: prev_selected,
        });
        self.selected_frame = prev
            .selected_frame
            .min(self.frames.len().saturating_sub(1));
        if self.frames.is_empty() {
            self.playing = false;
        }
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let prev_selected = self.selected_frame;
        self.undo_stack.push(UndoSnapshot {
            frames: std::mem::replace(&mut self.frames, next.frames),
            selected_frame: prev_selected,
        });
        self.selected_frame = next
            .selected_frame
            .min(self.frames.len().saturating_sub(1));
        if self.frames.is_empty() {
            self.playing = false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_initializes_tabs_and_supports_shift_duplicate_undo_redo() {
        let mut e = LightingEditorState::new();
        assert!(!e.gallery_initialized);
        assert!(!e.animations_initialized);
        e.select_workspace_tab(LightingWorkspaceTab::EffectGallery);
        assert!(e.gallery_initialized);
        assert!(!e.animations_initialized);
        e.select_workspace_tab(LightingWorkspaceTab::Animations);
        assert!(e.animations_initialized);

        let mut cells = vec![[0, 0, 0]; 4];
        cells[0] = [255, 0, 0];
        e.add_frame(AnimationFrameState {
            hold_ms: 200,
            fade_ms: 50,
            cells,
        });
        e.duplicate_selected_frame(true, 4);
        assert_eq!(e.frames.len(), 2);
        assert_eq!(e.selected_frame, 1);
        assert_eq!(e.frames[1].cells[1], [255, 0, 0]);
        assert_eq!(e.frames[1].cells[0], [0, 0, 0]);

        e.apply_times_to_all_frames(300, 100);
        assert_eq!(e.frames[0].hold_ms, 300);
        assert!(e.undo());
        assert_eq!(e.frames[0].hold_ms, 200);
        assert_eq!(e.selected_frame, 1);
        assert!(e.redo());
        assert_eq!(e.frames[0].hold_ms, 300);
        assert_eq!(e.selected_frame, 1);

        // Undoing back to an empty timeline stops active playback and restores selection.
        e.playing = true;
        assert!(e.undo()); // revert apply_times_to_all_frames
        assert!(e.undo()); // revert duplicate_selected_frame
        assert_eq!(e.selected_frame, 0);
        assert!(e.redo()); // redo duplicate_selected_frame
        assert_eq!(e.selected_frame, 1);
        assert!(e.undo()); // revert duplicate_selected_frame
        assert!(e.undo()); // revert add_frame
        assert!(e.frames.is_empty());
        assert_eq!(e.selected_frame, 0);
        assert!(!e.playing);
    }
}
