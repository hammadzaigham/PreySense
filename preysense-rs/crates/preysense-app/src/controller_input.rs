//! Demand-driven XInput controller edge detector for `QuickGamingWindow`
//! matching `QuickGamingWindow.Controller.cs` (65 ms active-only polling,
//! priming frame on activation, ±16000 thumbstick threshold).

pub const CONTROLLER_POLL_INTERVAL_MS: u64 = 65;
pub const THUMBSTICK_THRESHOLD: i16 = 16_000;

pub const XINPUT_UP: u16 = 0x0001;
pub const XINPUT_DOWN: u16 = 0x0002;
pub const XINPUT_LEFT: u16 = 0x0004;
pub const XINPUT_RIGHT: u16 = 0x0008;
pub const XINPUT_CONFIRM_A: u16 = 0x1000;
pub const XINPUT_BACK_B: u16 = 0x2000;
pub const XINPUT_FAVORITE_X: u16 = 0x4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RawControllerSample {
    pub buttons: u16,
    pub left_x: i16,
    pub left_y: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerNavAction {
    None,
    Close,
    Confirm,
    ToggleFavorite,
    Move { row_delta: i32, col_delta: i32 },
}

#[derive(Debug, Default)]
pub struct ControllerNavState {
    prior_buttons: [u16; 4],
    prime: bool,
}

impl ControllerNavState {
    pub const fn new() -> Self {
        Self {
            prior_buttons: [0; 4],
            prime: true,
        }
    }

    pub fn on_activated(&mut self) {
        self.prime = true;
    }

    pub fn poll(&mut self, samples: [Option<RawControllerSample>; 4]) -> ControllerNavAction {
        let mut pressed = 0u16;
        for (idx, sample) in samples.iter().enumerate() {
            let mut current = 0u16;
            if let Some(s) = sample {
                current = s.buttons;
                if s.left_x < -THUMBSTICK_THRESHOLD {
                    current |= XINPUT_LEFT;
                }
                if s.left_x > THUMBSTICK_THRESHOLD {
                    current |= XINPUT_RIGHT;
                }
                if s.left_y < -THUMBSTICK_THRESHOLD {
                    current |= XINPUT_DOWN;
                }
                if s.left_y > THUMBSTICK_THRESHOLD {
                    current |= XINPUT_UP;
                }
            }
            pressed |= current & !self.prior_buttons[idx];
            self.prior_buttons[idx] = current;
        }

        if self.prime {
            self.prime = false;
            return ControllerNavAction::None;
        }

        if (pressed & XINPUT_BACK_B) != 0 {
            ControllerNavAction::Close
        } else if (pressed & XINPUT_FAVORITE_X) != 0 {
            ControllerNavAction::ToggleFavorite
        } else if (pressed & XINPUT_CONFIRM_A) != 0 {
            ControllerNavAction::Confirm
        } else if (pressed & XINPUT_UP) != 0 {
            ControllerNavAction::Move {
                row_delta: -1,
                col_delta: 0,
            }
        } else if (pressed & XINPUT_DOWN) != 0 {
            ControllerNavAction::Move {
                row_delta: 1,
                col_delta: 0,
            }
        } else if (pressed & XINPUT_LEFT) != 0 {
            ControllerNavAction::Move {
                row_delta: 0,
                col_delta: -1,
            }
        } else if (pressed & XINPUT_RIGHT) != 0 {
            ControllerNavAction::Move {
                row_delta: 0,
                col_delta: 1,
            }
        } else {
            ControllerNavAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_priming_frame_and_emits_rising_edge_actions() {
        let mut s = ControllerNavState::new();
        let held = [
            Some(RawControllerSample {
                buttons: XINPUT_CONFIRM_A,
                left_x: 0,
                left_y: 0,
            }),
            None,
            None,
            None,
        ];
        // Activation priming frame swallows already-held A.
        assert_eq!(s.poll(held), ControllerNavAction::None);
        // Holding A continues to produce no repeat.
        assert_eq!(s.poll(held), ControllerNavAction::None);
        // Thumbstick down emits Move(+1, 0).
        let stick = [
            Some(RawControllerSample {
                buttons: 0,
                left_x: 0,
                left_y: -20_000,
            }),
            None,
            None,
            None,
        ];
        assert_eq!(
            s.poll(stick),
            ControllerNavAction::Move {
                row_delta: 1,
                col_delta: 0
            }
        );
    }
}
