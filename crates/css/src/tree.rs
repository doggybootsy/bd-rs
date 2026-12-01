//! What the engine needs from a tree. Implemented by the runtime's style tree
//! (AccessKit-backed now, GPUI-backed later) and by test mocks.

use crate::selector::{Atom, BdImpl, PseudoClass};
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::bloom::BloomFilter;
use selectors::context::MatchingContext;
use selectors::matching::ElementSelectorFlags;
use selectors::OpaqueElement;
use std::fmt::Debug;
use std::ptr::NonNull;

/// Interaction / accessibility state bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ElementState(pub u32);

impl ElementState {
    pub const HOVER: u32 = 1 << 0;
    pub const ACTIVE: u32 = 1 << 1;
    pub const FOCUS: u32 = 1 << 2;
    pub const FOCUS_VISIBLE: u32 = 1 << 3;
    pub const DISABLED: u32 = 1 << 4;
    pub const CHECKED: u32 = 1 << 5;
    pub const SELECTED: u32 = 1 << 6;
    pub const EXPANDED: u32 = 1 << 7;

    pub fn has(self, bit: u32) -> bool {
        self.0 & bit != 0
    }
}

/// A node of the style tree. Cheap `Copy` handle (index, pointer...).
pub trait StyleNode: Copy + Debug {
    /// Unique, stable for the node's lifetime, never 0.
    fn key(&self) -> usize;
    fn parent(&self) -> Option<Self>;
    fn prev_sibling(&self) -> Option<Self>;
    fn next_sibling(&self) -> Option<Self>;
    fn first_child(&self) -> Option<Self>;
    /// Generated tag name (`div`, `text`, `img`, `button`...).
    fn tag(&self) -> &str;
    fn id(&self) -> Option<&str>;
    fn has_class(&self, class: &str) -> bool;
    /// Generated attributes (`role`, `aria-*`, `view`, ...) **and** Discord's
    /// original node styles by CSS property name (`display`, `padding-left`,
    /// ...), formatted with [`crate::style_attr`]. Never BD's computed styles.
    fn attr(&self, name: &str) -> Option<&str>;
    fn state(&self) -> ElementState;

    /// `:view(Name)`: this node or an ancestor has `view` attr `…::Name` or `Name`.
    fn in_view(&self, name: &str) -> bool {
        let mut n = Some(*self);
        while let Some(x) = n {
            if let Some(v) = x.attr("view") {
                if v == name || v.rsplit("::").next() == Some(name) {
                    return true;
                }
            }
            n = x.parent();
        }
        false
    }
}

/// Adapter implementing `selectors::Element` for any [`StyleNode`].
#[derive(Clone, Copy, Debug)]
pub struct El<N>(pub N);

impl<N: StyleNode> selectors::Element for El<N> {
    type Impl = BdImpl;

    fn opaque(&self) -> OpaqueElement {
        OpaqueElement::from_ptr(NonNull::new(self.0.key() as *mut ()).expect("StyleNode::key must be non-zero"))
    }
    fn parent_element(&self) -> Option<Self> {
        self.0.parent().map(El)
    }
    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }
    fn containing_shadow_host(&self) -> Option<Self> {
        None
    }
    fn is_pseudo_element(&self) -> bool {
        false
    }
    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling().map(El)
    }
    fn next_sibling_element(&self) -> Option<Self> {
        self.0.next_sibling().map(El)
    }
    fn first_element_child(&self) -> Option<Self> {
        self.0.first_child().map(El)
    }
    fn is_html_element_in_html_document(&self) -> bool {
        false
    }
    fn has_local_name(&self, local_name: &Atom) -> bool {
        self.0.tag() == local_name.as_str()
    }
    fn has_namespace(&self, _ns: &Atom) -> bool {
        true
    }
    fn is_same_type(&self, other: &Self) -> bool {
        self.0.tag() == other.0.tag()
    }
    fn attr_matches(
        &self,
        _ns: &NamespaceConstraint<&Atom>,
        local_name: &Atom,
        operation: &AttrSelectorOperation<&Atom>,
    ) -> bool {
        let value = match local_name.as_str() {
            "id" => self.0.id(),
            name => self.0.attr(name),
        };
        value.is_some_and(|v| operation.eval_str(v))
    }
    fn match_non_ts_pseudo_class(&self, pc: &PseudoClass, _context: &mut MatchingContext<BdImpl>) -> bool {
        let s = self.0.state();
        match pc {
            PseudoClass::Hover => s.has(ElementState::HOVER),
            PseudoClass::Active => s.has(ElementState::ACTIVE),
            PseudoClass::Focus => s.has(ElementState::FOCUS),
            PseudoClass::FocusVisible => s.has(ElementState::FOCUS_VISIBLE),
            PseudoClass::FocusWithin => {
                // self or any descendant focused
                fn any_focus<N: StyleNode>(n: N) -> bool {
                    if n.state().has(ElementState::FOCUS) {
                        return true;
                    }
                    let mut c = n.first_child();
                    while let Some(x) = c {
                        if any_focus(x) {
                            return true;
                        }
                        c = x.next_sibling();
                    }
                    false
                }
                any_focus(self.0)
            }
            PseudoClass::Disabled => s.has(ElementState::DISABLED),
            PseudoClass::Enabled => !s.has(ElementState::DISABLED),
            PseudoClass::Checked => s.has(ElementState::CHECKED),
            PseudoClass::Selected => s.has(ElementState::SELECTED),
            PseudoClass::Expanded => s.has(ElementState::EXPANDED),
            PseudoClass::View(v) => self.0.in_view(v.as_str()),
        }
    }
    fn match_pseudo_element(
        &self,
        pe: &crate::selector::PseudoElement,
        _context: &mut MatchingContext<BdImpl>,
    ) -> bool {
        match *pe {}
    }
    fn apply_selector_flags(&self, _flags: ElementSelectorFlags) {}
    fn is_link(&self) -> bool {
        false
    }
    fn is_html_slot_element(&self) -> bool {
        false
    }
    fn has_id(&self, id: &Atom, case_sensitivity: CaseSensitivity) -> bool {
        self.0.id().is_some_and(|mine| case_sensitivity.eq(mine.as_bytes(), id.as_str().as_bytes()))
    }
    fn has_class(&self, name: &Atom, _case_sensitivity: CaseSensitivity) -> bool {
        self.0.has_class(name.as_str())
    }
    fn has_custom_state(&self, _name: &Atom) -> bool {
        false
    }
    fn imported_part(&self, _name: &Atom) -> Option<Atom> {
        None
    }
    fn is_part(&self, _name: &Atom) -> bool {
        false
    }
    fn is_empty(&self) -> bool {
        self.0.first_child().is_none()
    }
    fn is_root(&self) -> bool {
        self.0.parent().is_none()
    }
    fn add_element_unique_hashes(&self, _filter: &mut BloomFilter) -> bool {
        false
    }
}
