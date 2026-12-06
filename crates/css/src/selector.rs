//! `selectors` integration: our `SelectorImpl`, pseudo-classes and parser.

use cssparser::{ParseError, Parser as CssParser, ToCss};
use precomputed_hash::PrecomputedHash;
use selectors::parser::{NonTSPseudoClass, PseudoElement as PseudoElementTrait, SelectorImpl, SelectorParseErrorKind};
use std::fmt;
use std::sync::Arc;

/// Interned-ish string used for identifiers, tag names and attribute values.
#[derive(Clone, PartialEq, Eq, Hash, Default, Debug)]
pub struct Atom(pub Arc<str>);

impl Atom {
	pub fn as_str(&self) -> &str {
		&self.0
	}
}
impl From<&str> for Atom {
	fn from(s: &str) -> Self {
		Atom(Arc::from(s))
	}
}
impl AsRef<str> for Atom {
	fn as_ref(&self) -> &str {
		&self.0
	}
}
impl ToCss for Atom {
	fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
		cssparser::serialize_identifier(&self.0, dest)
	}
}
impl PrecomputedHash for Atom {
	fn precomputed_hash(&self) -> u32 {
		hash(&self.0)
	}
}

/// The hash selectors use for names (FNV-1a): ancestors' tags, ids and
/// classes go into the matching Bloom filter with it.
pub fn hash(s: &str) -> u32 {
	let mut h: u32 = 0x811c_9dc5;
	for b in s.bytes() {
		h ^= b as u32;
		h = h.wrapping_mul(0x0100_0193);
	}
	h
}

/// Non tree-structural pseudo-classes we support.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PseudoClass {
	Hover,
	Active,
	Focus,
	FocusVisible,
	FocusWithin,
	Disabled,
	Enabled,
	Checked,
	/// BD: AccessKit "selected" state
	Selected,
	/// BD: AccessKit "expanded" state
	Expanded,
	/// BD: `:view(ProfileView)` — element is inside a GPUI view of that type
	View(Atom),
}

impl ToCss for PseudoClass {
	fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
		dest.write_str(match self {
			PseudoClass::Hover => ":hover",
			PseudoClass::Active => ":active",
			PseudoClass::Focus => ":focus",
			PseudoClass::FocusVisible => ":focus-visible",
			PseudoClass::FocusWithin => ":focus-within",
			PseudoClass::Disabled => ":disabled",
			PseudoClass::Enabled => ":enabled",
			PseudoClass::Checked => ":checked",
			PseudoClass::Selected => ":selected",
			PseudoClass::Expanded => ":expanded",
			PseudoClass::View(v) => {
				dest.write_str(":view(")?;
				v.to_css(dest)?;
				return dest.write_str(")");
			}
		})
	}
}

impl NonTSPseudoClass for PseudoClass {
	fn is_active_or_hover(&self) -> bool {
		matches!(self, PseudoClass::Hover | PseudoClass::Active)
	}
	fn is_user_action_state(&self) -> bool {
		matches!(
			self,
			PseudoClass::Hover | PseudoClass::Active | PseudoClass::Focus | PseudoClass::FocusVisible | PseudoClass::FocusWithin
		)
	}
}

/// Generated-content pseudo-elements: a text node BD adds before or after
/// an element's children (see `StyleEngine::compute_pseudo`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PseudoElement {
	Before,
	After,
}

impl PseudoElement {
	pub fn name(self) -> &'static str {
		match self {
			Self::Before => "before",
			Self::After => "after",
		}
	}
}

impl ToCss for PseudoElement {
	fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
		write!(dest, "::{}", self.name())
	}
}
impl PseudoElementTrait for PseudoElement {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BdImpl;

impl SelectorImpl for BdImpl {
	type ExtraMatchingData<'a> = ();
	type AttrValue = Atom;
	type Identifier = Atom;
	type LocalName = Atom;
	type NamespaceUrl = Atom;
	type NamespacePrefix = Atom;
	type BorrowedNamespaceUrl = Atom;
	type BorrowedLocalName = Atom;
	type NonTSPseudoClass = PseudoClass;
	type PseudoElement = PseudoElement;
}

pub type SelectorList = selectors::SelectorList<BdImpl>;
pub type Selector = selectors::parser::Selector<BdImpl>;

pub struct SelParser;

impl<'i> selectors::parser::Parser<'i> for SelParser {
	type Impl = BdImpl;
	type Error = SelectorParseErrorKind;

	fn parse_is_and_where(&self) -> bool {
		true
	}
	fn parse_has(&self) -> bool {
		true
	}
	fn parse_nth_child_of(&self) -> bool {
		true
	}

	fn parse_pseudo_element(&self, name: &str) -> Result<PseudoElement, ParseError<Self::Error>> {
		match name.to_ascii_lowercase().as_str() {
			"before" => Ok(PseudoElement::Before),
			"after" => Ok(PseudoElement::After),
			_ => Err(ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement)),
		}
	}

	fn parse_non_ts_pseudo_class(&self, name: &str) -> Result<PseudoClass, ParseError<Self::Error>> {
		match_ignore_ascii_case_str(name).ok_or_else(|| ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement))
	}

	fn parse_non_ts_functional_pseudo_class(
		&self,
		name: &str,
		parser: &mut CssParser<'i>,
		_after_part: bool,
	) -> Result<PseudoClass, ParseError<Self::Error>> {
		if name.eq_ignore_ascii_case("view") {
			let ident = parser.expect_ident()?.to_string();
			return Ok(PseudoClass::View(Atom::from(ident.as_str())));
		}
		let _ = parser;
		Err(ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement))
	}
}

fn match_ignore_ascii_case_str(name: &str) -> Option<PseudoClass> {
	Some(match name.to_ascii_lowercase().as_str() {
		"hover" => PseudoClass::Hover,
		"active" => PseudoClass::Active,
		"focus" => PseudoClass::Focus,
		"focus-visible" => PseudoClass::FocusVisible,
		"focus-within" => PseudoClass::FocusWithin,
		"disabled" => PseudoClass::Disabled,
		"enabled" => PseudoClass::Enabled,
		"checked" => PseudoClass::Checked,
		"selected" => PseudoClass::Selected,
		"expanded" => PseudoClass::Expanded,
		_ => return None,
	})
}
