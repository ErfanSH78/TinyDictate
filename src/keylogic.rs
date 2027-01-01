//! Pure push-to-talk state machine, independent of Win32 and threads.
//!
//! The low-level keyboard hook feeds key events here to decide instantly what
//! to suppress and which action the controller should take. The controller
//! reports worker results, timeouts and cancels back so the machine mirrors the
//! real session state (Idle -> Recording -> Processing -> Idle).

/// A press shorter than this is treated as an accidental tap by the worker.
pub const SHORT_PRESS_MS: u64 = 200;
/// Escape cancels an active recording or a pending transcription.
pub const VK_ESCAPE: u32 = 0x1B;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Recording,
    Processing,
}

/// Actions emitted to the controller (and the worker).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEvent {
    /// Hotkey went down: start recording.
    Start,
    /// Hotkey went up: stop and transcribe. `short` is true for taps < 200 ms.
    Stop { short: bool },
    /// Escape pressed while recording or processing.
    Cancel,
}

/// What the hook should do with the current key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyOutcome {
    /// `true` means swallow the key (return 1 from the hook callback).
    pub suppress: bool,
    pub event: Option<KeyEvent>,
}

impl KeyOutcome {
    const PASS: Self = Self {
        suppress: false,
        event: None,
    };
    const SWALLOW: Self = Self {
        suppress: true,
        event: None,
    };
    const fn action(event: KeyEvent) -> Self {
        Self {
            suppress: true,
            event: Some(event),
        }
    }
}

/// What a controller-side timeout did to the state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeoutAction {
    None,
    /// Recording exceeded the maximum length; the worker must be killed.
    AbortRecording,
    /// The worker did not answer a stop/cancel in time; it must be killed.
    AbortProcessing,
}

pub struct KeyMachine {
    state: State,
    /// Current hotkey binding; the menu may change it at any time.
    hotkey_vk: u32,
    /// Snapshot of the key that actually started the current recording.
    active_vk: Option<u32>,
    started_ms: u64,
    /// True while we swallowed an Escape key-down and still own its key-up.
    /// This flag survives state resets (worker idle / force idle / timeout) so
    /// the matching `WM_KEYUP` can never leak to the foreground window.
    swallow_esc_up: bool,
}

impl KeyMachine {
    pub fn new(hotkey_vk: i32) -> Self {
        Self {
            state: State::Idle,
            hotkey_vk: hotkey_vk as u32,
            active_vk: None,
            started_ms: 0,
            swallow_esc_up: false,
        }
    }

    #[cfg(test)]
    pub fn state(&self) -> State {
        self.state
    }

    /// Changes the binding for future presses only; a recording already in
    /// progress keeps its own `active_vk`, so changing the hotkey mid-hold
    /// cannot leave the machine stuck in Recording.
    pub fn set_hotkey(&mut self, hotkey_vk: i32) {
        self.hotkey_vk = hotkey_vk as u32;
    }

    /// Handles one non-injected keyboard event. `now_ms` is a monotonic clock.
    pub fn on_key(&mut self, vk: u32, down: bool, now_ms: u64) -> KeyOutcome {
        if vk == VK_ESCAPE {
            return self.on_escape(down);
        }
        if down {
            self.on_key_down(vk, now_ms)
        } else {
            self.on_key_up(vk, now_ms)
        }
    }

    fn on_escape(&mut self, down: bool) -> KeyOutcome {
        if down {
            match self.state {
                State::Recording | State::Processing => {
                    self.swallow_esc_up = true;
                    // Cancelling moves to Processing so the later release of
                    // the still-held hotkey is swallowed without a Stop event.
                    self.state = State::Processing;
                    KeyOutcome::action(KeyEvent::Cancel)
                }
                State::Idle => {
                    // A fresh Escape press made while idle is passed through;
                    // make sure no stale flag can swallow its key-up.
                    self.swallow_esc_up = false;
                    KeyOutcome::PASS
                }
            }
        } else if self.swallow_esc_up {
            self.swallow_esc_up = false;
            KeyOutcome::SWALLOW
        } else {
            KeyOutcome::PASS
        }
    }

    fn on_key_down(&mut self, vk: u32, now_ms: u64) -> KeyOutcome {
        match self.state {
            State::Idle => {
                if vk == self.hotkey_vk {
                    self.state = State::Recording;
                    self.active_vk = Some(vk);
                    self.started_ms = now_ms;
                    KeyOutcome::action(KeyEvent::Start)
                } else {
                    KeyOutcome::PASS
                }
            }
            State::Recording => {
                // Auto-repeats of the held hotkey, a hotkey changed mid-hold,
                // or presses of the new binding are all swallowed and ignored.
                if Some(vk) == self.active_vk || vk == self.hotkey_vk {
                    KeyOutcome::SWALLOW
                } else {
                    KeyOutcome::PASS
                }
            }
            State::Processing => {
                // Presses while busy are ignored; swallow our own hotkey keys
                // so they do not leak into the foreground application.
                if Some(vk) == self.active_vk || vk == self.hotkey_vk {
                    KeyOutcome::SWALLOW
                } else {
                    KeyOutcome::PASS
                }
            }
        }
    }

    fn on_key_up(&mut self, vk: u32, now_ms: u64) -> KeyOutcome {
        match self.state {
            State::Recording if Some(vk) == self.active_vk => {
                let short = now_ms.saturating_sub(self.started_ms) < SHORT_PRESS_MS;
                self.state = State::Processing;
                KeyOutcome::action(KeyEvent::Stop { short })
            }
            State::Recording | State::Processing
                if Some(vk) == self.active_vk || vk == self.hotkey_vk =>
            {
                // A release without a matching start (e.g. the new hotkey, or
                // the active key after a timeout reset) must not leak.
                KeyOutcome::SWALLOW
            }
            _ => KeyOutcome::PASS,
        }
    }

    /// The worker reported `S\tidle` (finished, cancelled or short press).
    pub fn on_worker_idle(&mut self) {
        if self.state == State::Processing {
            self.state = State::Idle;
            self.active_vk = None;
            // `swallow_esc_up` is intentionally kept: the Escape key may still
            // be physically held and its key-up must remain swallowed.
        }
    }

    /// Unconditional reset after an error or a killed worker.
    pub fn force_idle(&mut self) {
        self.state = State::Idle;
        self.active_vk = None;
        // Keep `swallow_esc_up` for the same reason as in `on_worker_idle`.
    }

    /// Maximum recording length expired.
    pub fn on_max_recording_timeout(&mut self) -> TimeoutAction {
        if self.state == State::Recording {
            self.force_idle();
            TimeoutAction::AbortRecording
        } else {
            TimeoutAction::None
        }
    }

    /// The worker did not answer stop/cancel within the deadline.
    pub fn on_stop_timeout(&mut self) -> TimeoutAction {
        if self.state == State::Processing {
            self.force_idle();
            TimeoutAction::AbortProcessing
        } else {
            TimeoutAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const F9: u32 = 0x78;
    const F8: u32 = 0x77;

    fn started_machine() -> KeyMachine {
        let mut m = KeyMachine::new(F9 as i32);
        let out = m.on_key(F9, true, 1_000);
        assert!(out.suppress);
        assert_eq!(out.event, Some(KeyEvent::Start));
        assert_eq!(m.state(), State::Recording);
        m
    }

    #[test]
    fn short_press_is_flagged_as_short() {
        let mut m = started_machine();
        let out = m.on_key(F9, false, 1_120);
        assert!(out.suppress);
        assert_eq!(out.event, Some(KeyEvent::Stop { short: true }));
        assert_eq!(m.state(), State::Processing);
    }

    #[test]
    fn long_press_is_not_short() {
        let mut m = started_machine();
        let out = m.on_key(F9, false, 1_450);
        assert_eq!(out.event, Some(KeyEvent::Stop { short: false }));
    }

    #[test]
    fn auto_repeat_while_recording_is_swallowed_without_new_events() {
        let mut m = started_machine();
        for t in [1_030, 1_060, 1_090] {
            let out = m.on_key(F9, true, t);
            assert!(out.suppress);
            assert_eq!(out.event, None);
        }
        assert_eq!(m.state(), State::Recording);
    }

    #[test]
    fn press_during_processing_is_ignored_and_suppressed() {
        let mut m = started_machine();
        let _ = m.on_key(F9, false, 1_400);
        let out = m.on_key(F9, true, 1_500);
        assert!(out.suppress);
        assert_eq!(out.event, None);
        assert_eq!(m.state(), State::Processing);
        let out_up = m.on_key(F9, false, 1_520);
        assert!(out_up.suppress);
        assert_eq!(out_up.event, None);
        assert_eq!(m.state(), State::Processing);
        m.on_worker_idle();
        assert_eq!(m.state(), State::Idle);
        let restart = m.on_key(F9, true, 2_000);
        assert_eq!(restart.event, Some(KeyEvent::Start));
    }

    #[test]
    fn changing_hotkey_mid_recording_does_not_get_stuck() {
        let mut m = started_machine();
        m.set_hotkey(F8 as i32);
        // Pressing the new key during recording is swallowed and ignored.
        let new_down = m.on_key(F8, true, 1_100);
        assert!(new_down.suppress);
        assert_eq!(new_down.event, None);
        // Releasing the old (active) key still stops the recording.
        let old_up = m.on_key(F9, false, 1_300);
        assert!(old_up.suppress);
        assert_eq!(old_up.event, Some(KeyEvent::Stop { short: false }));
        m.on_worker_idle();
        // The new binding is used for the next dictation.
        let next = m.on_key(F8, true, 2_000);
        assert_eq!(next.event, Some(KeyEvent::Start));
    }

    #[test]
    fn escape_passes_through_when_idle() {
        let mut m = KeyMachine::new(F9 as i32);
        let down = m.on_key(VK_ESCAPE, true, 10);
        assert!(!down.suppress);
        assert_eq!(down.event, None);
        let up = m.on_key(VK_ESCAPE, false, 20);
        assert!(!up.suppress);
        assert_eq!(up.event, None);
    }

    #[test]
    fn escape_cancels_recording_and_suppresses_down_and_up() {
        let mut m = started_machine();
        let down = m.on_key(VK_ESCAPE, true, 1_200);
        assert!(down.suppress);
        assert_eq!(down.event, Some(KeyEvent::Cancel));
        let up = m.on_key(VK_ESCAPE, false, 1_220);
        assert!(up.suppress);
        assert_eq!(up.event, None);
        // Real key-up of the hotkey after cancel is swallowed, no Stop event.
        let hotkey_up = m.on_key(F9, false, 1_300);
        assert!(hotkey_up.suppress);
        assert_eq!(hotkey_up.event, None);
        // The controller resets once the worker is idle.
        m.on_worker_idle();
        assert_eq!(m.state(), State::Idle);
    }

    #[test]
    fn escape_cancels_processing() {
        let mut m = started_machine();
        let _ = m.on_key(F9, false, 1_400);
        let down = m.on_key(VK_ESCAPE, true, 1_500);
        assert!(down.suppress);
        assert_eq!(down.event, Some(KeyEvent::Cancel));
        assert_eq!(m.state(), State::Processing);
    }

    #[test]
    fn escape_key_up_stays_swallowed_after_worker_goes_idle() {
        let mut m = started_machine();
        let down = m.on_key(VK_ESCAPE, true, 1_200);
        assert!(down.suppress);
        assert_eq!(down.event, Some(KeyEvent::Cancel));
        // The worker answers `S idle` while the user is still holding Escape.
        m.on_worker_idle();
        assert_eq!(m.state(), State::Idle);
        // Releasing Escape now must still be swallowed, with no action.
        let up = m.on_key(VK_ESCAPE, false, 1_400);
        assert!(up.suppress);
        assert_eq!(up.event, None);
        // The flag is cleared: a later Escape in Idle passes down and up.
        let fresh_down = m.on_key(VK_ESCAPE, true, 2_000);
        assert!(!fresh_down.suppress);
        assert_eq!(fresh_down.event, None);
        let fresh_up = m.on_key(VK_ESCAPE, false, 2_050);
        assert!(!fresh_up.suppress);
        assert_eq!(fresh_up.event, None);
    }

    #[test]
    fn escape_key_up_stays_swallowed_after_force_idle() {
        let mut m = started_machine();
        let down = m.on_key(VK_ESCAPE, true, 1_200);
        assert_eq!(down.event, Some(KeyEvent::Cancel));
        // An error path resets the state machine before Escape is released.
        m.force_idle();
        assert_eq!(m.state(), State::Idle);
        let up = m.on_key(VK_ESCAPE, false, 1_300);
        assert!(up.suppress);
        assert_eq!(up.event, None);
    }

    #[test]
    fn max_recording_timeout_only_aborts_recording() {
        let mut idle = KeyMachine::new(F9 as i32);
        assert_eq!(idle.on_max_recording_timeout(), TimeoutAction::None);

        let mut m = started_machine();
        assert_eq!(m.on_max_recording_timeout(), TimeoutAction::AbortRecording);
        assert_eq!(m.state(), State::Idle);
        // The stale release after the abort never emits a Stop event.
        let out = m.on_key(F9, false, 200_000);
        assert_eq!(out.event, None);
        assert_eq!(m.state(), State::Idle);
        // A fresh press works normally again.
        let again = m.on_key(F9, true, 200_500);
        assert_eq!(again.event, Some(KeyEvent::Start));
    }

    #[test]
    fn stop_timeout_only_aborts_processing() {
        let mut m = started_machine();
        assert_eq!(m.on_stop_timeout(), TimeoutAction::None);
        let _ = m.on_key(F9, false, 1_400);
        assert_eq!(m.on_stop_timeout(), TimeoutAction::AbortProcessing);
        assert_eq!(m.state(), State::Idle);
    }

    #[test]
    fn unrelated_keys_pass_through() {
        let mut m = started_machine();
        let out = m.on_key(b'A' as u32, true, 1_050);
        assert!(!out.suppress);
        assert_eq!(out.event, None);
        let out = m.on_key(b'A' as u32, false, 1_080);
        assert!(!out.suppress);
    }
}
