//! Input events. Backends feed raw pointer/keyboard input into
//! [`crate::Ui`]; the runtime hit-tests, keeps hover/active/focus state (the
//! CSS `:hover`, `:active`, `:focus` states) and dispatches handlers from the
//! target up to the root (bubbling).

use crate::tree::NodeId;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    Click,
    MouseDown,
    MouseUp,
    /// pointer moved (to the pressed element while a button is down)
    MouseMove,
    /// pointer entered / left the element (don't bubble)
    MouseEnter,
    MouseLeave,
    KeyDown,
    KeyUp,
    Focus,
    Blur,
    Wheel,
    /// input value edited
    Input,
    /// input committed (Enter, or blur after editing)
    Change,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// cmd on macOS, win/super elsewhere
    pub platform: bool,
}

/// Cloning shares the "stopped" flag, so a clone handed to a component's
/// forwarded `onclick` can still `stop()` the original.
#[derive(Debug, Clone)]
pub struct Event {
    pub kind: EventKind,
    /// element the event happened on
    pub target: NodeId,
    /// pointer position (window coords, logical px)
    pub x: f32,
    pub y: f32,
    /// key name for key events (`"a"`, `"enter"`, `"escape"`, …)
    pub key: Option<String>,
    pub modifiers: Modifiers,
    /// wheel delta
    pub delta: (f32, f32),
    /// input value (`Input`/`Change`)
    pub value: Option<String>,
    /// a mouse button is held (`MouseMove` during a drag)
    pub pressed: bool,
    pub(crate) stopped: Rc<Cell<bool>>,
}

impl Event {
    pub(crate) fn new(kind: EventKind, target: NodeId) -> Self {
        Event { kind, target, x: 0.0, y: 0.0, key: None, modifiers: Modifiers::default(), delta: (0.0, 0.0), value: None, pressed: false, stopped: Rc::new(Cell::new(false)) }
    }

    /// Don't bubble further, and skip the default action (Tab moving focus,
    /// wheel scrolling, input editing). `e.stopPropagation()` + `preventDefault()`.
    pub fn stop(&self) {
        self.stopped.set(true);
    }

    /// `"cmd-c"`-style match: modifiers + key, case-insensitive.
    pub fn is(&self, combo: &str) -> bool {
        let Some(k) = &self.key else { return false };
        let mut m = Modifiers::default();
        let mut key = "";
        for part in combo.split('-') {
            match part.to_ascii_lowercase().as_str() {
                "shift" => m.shift = true,
                "ctrl" => m.ctrl = true,
                "alt" => m.alt = true,
                "cmd" | "super" | "win" | "platform" => m.platform = true,
                _ => key = part,
            }
        }
        m == self.modifiers && k.eq_ignore_ascii_case(key)
    }
}
