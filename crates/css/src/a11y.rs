//! Phase A style tree: how an AccessKit element becomes a style node.
//!
//! Forward-compatible with Phase B (real GPUI elements): the tag is the
//! closest GPUI element kind, so `div[role=button]` keeps matching once real
//! kinds arrive. Everything else is an attribute or a state.
//!
//! | AccessKit                  | style node                         |
//! |----------------------------|------------------------------------|
//! | role `AXStaticText`        | tag `text`, `[role=static-text]`   |
//! | role `AXHeading`           | tag `text`, `[role=heading]`       |
//! | role `AXImage`             | tag `img`, `[role=image]`          |
//! | role `AXTextField/Area`    | tag `input`                        |
//! | any other role             | tag `div`, `[role=<kebab role>]`   |
//! | label / title / value      | `[aria-label]`, `[title]`, `[value]` |
//! | identifier                 | `#id`                              |
//! | selected/expanded/disabled/checked/focused | `:selected` … `:focus` |
//! | innermost GPUI view (when tracked)         | view + module classes, `[view]` |

use crate::owned::NodeData;
use crate::tree::ElementState;

/// `AXStaticText` → `static-text`, `AXButton` → `button`.
pub fn role_name(ax_role: &str) -> String {
    let r = ax_role.strip_prefix("AX").unwrap_or(ax_role);
    crate::naming::camel_to_kebab(r)
}

/// Closest GPUI element kind for an AccessKit role.
pub fn tag_for_role(ax_role: &str) -> &'static str {
    match ax_role {
        "AXStaticText" | "AXHeading" => "text",
        "AXImage" => "img",
        "AXTextField" | "AXTextArea" | "AXSearchField" | "AXComboBox" => "input",
        _ => "div",
    }
}

pub fn state_bits(states: &[String]) -> u32 {
    states
        .iter()
        .map(|s| match s.as_str() {
            "selected" => ElementState::SELECTED,
            "expanded" => ElementState::EXPANDED,
            "disabled" => ElementState::DISABLED,
            "checked" => ElementState::CHECKED,
            "focused" => ElementState::FOCUS,
            "hovered" => ElementState::HOVER,
            _ => 0,
        })
        .fold(0, |a, b| a | b)
}

/// Build a style node from AccessKit fields.
pub fn node(
    ax_role: &str,
    label: Option<&str>,
    title: Option<&str>,
    value: Option<&str>,
    identifier: Option<&str>,
    states: &[String],
    view: Option<&str>,
) -> NodeData {
    let mut n = NodeData::new(tag_for_role(ax_role));
    n.attrs.push(("role".into(), role_name(ax_role)));
    for (k, v) in [("aria-label", label), ("title", title), ("value", value)] {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            n.attrs.push((k.into(), v.into()));
        }
    }
    n.id = identifier.filter(|s| !s.is_empty()).map(str::to_owned);
    n.state = state_bits(states);
    if let Some(v) = view.and_then(crate::naming::view_names) {
        n.classes = v.classes();
        n.attrs.push(("view".into(), v.view));
    }
    n
}
