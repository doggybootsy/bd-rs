//! Opt-in Windows x64 adapter for the verified 2.0.101989 style computation.
use crate::style::Scope;
use bd_css::{ComputedStyle, PropertyId as P, Value, values::Length};
use sha2::{Digest, Sha256};
use std::{
	cell::RefCell,
	collections::HashMap,
	path::PathBuf,
	sync::{
		OnceLock,
		atomic::{AtomicUsize, Ordering},
	},
};

const IMAGE: &str = "12419bc30b7ed74ed5d02dbbf6da0a9ae6df7266c8d2153a9c93f461b2737085";
const COMPUTE: usize = 0xcf99be0;
const STYLE_SIZE: usize = 0x278;
mod inspector;
mod paint;
pub(crate) mod settings;
mod sidebar;
pub(crate) use sidebar::drawn;
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static VERSION: AtomicUsize = AtomicUsize::new(1);
static LITERALS: OnceLock<&'static [u8]> = OnceLock::new();
pub(super) static THEMES: OnceLock<PathBuf> = OnceLock::new();

pub(super) fn invalidate() {
	VERSION.fetch_add(1, Ordering::Release);
}

#[cfg(all(test, feature = "native-gpui-tests"))]
#[test]
fn check_layout_encoding() {
	use gpui::{DefiniteLength, Length as GpLength, Style, px, rems};
	use std::mem::{offset_of, size_of};
	assert_eq!(size_of::<Style>(), STYLE_SIZE);
	assert_eq!(
		[
			gpui::Display::Block as u8,
			gpui::Display::Flex as u8,
			gpui::Display::None as u8
		],
		[0, 1, 3]
	);
	assert_eq!(
		[
			gpui::FlexDirection::Row as u8,
			gpui::FlexDirection::Column as u8,
			gpui::FlexDirection::RowReverse as u8,
			gpui::FlexDirection::ColumnReverse as u8
		],
		[0, 1, 2, 3]
	);
	assert_eq!(
		[
			gpui::AlignItems::FlexStart as u8,
			gpui::AlignItems::FlexEnd as u8,
			gpui::AlignItems::Center as u8,
			gpui::AlignItems::Stretch as u8
		],
		[2, 3, 4, 6]
	);
	assert_eq!(
		[
			gpui::JustifyContent::SpaceBetween as u8,
			gpui::JustifyContent::SpaceEvenly as u8,
			gpui::JustifyContent::SpaceAround as u8
		],
		[6, 7, 8]
	);
	assert_eq!(
		[
			offset_of!(Style, padding.top),
			offset_of!(Style, padding.right),
			offset_of!(Style, padding.bottom),
			offset_of!(Style, padding.left)
		],
		[0x140, 0x148, 0x150, 0x158]
	);
	assert_eq!(
		[
			offset_of!(Style, gap.width),
			offset_of!(Style, gap.height),
			offset_of!(Style, size.width),
			offset_of!(Style, size.height),
			offset_of!(Style, min_size),
			offset_of!(Style, max_size)
		],
		[0x160, 0x168, 0x1d8, 0x1e0, 0x1e8, 0x1f8]
	);
	assert_eq!(
		[
			offset_of!(Style, margin),
			offset_of!(Style, margin.left),
			offset_of!(Style, flex_basis),
			offset_of!(Style, flex_grow),
			offset_of!(Style, flex_shrink)
		],
		[0x208, 0x220, 0x228, 0x260, 0x264]
	);
	let mut style = Style::default();
	style.padding.top = px(6.).into();
	style.padding.right = rems(2.).into();
	style.margin.left = GpLength::Definite(DefiniteLength::Fraction(0.25));
	style.flex_basis = GpLength::Auto;
	let mut engine = bd_css::StyleEngine::new();
	engine.add_sheet(
		bd_css::Origin::Theme,
		"test",
		"#test { padding-top:6px; padding-right:2rem; margin-left:25%; flex-basis:auto; }",
	);
	let mut tree = bd_css::owned::OwnedTree::default();
	let mut node = bd_css::owned::NodeData::new("div");
	node.id = Some("test".into());
	let index = tree.add(None, node);
	let patch = Layout::from_css(&engine.compute(tree.node(index), None));
	assert_eq!(patch.0.len(), 7);
	for (offset, value) in patch.0 {
		assert_eq!(
			unsafe {
				(&raw const style)
					.cast::<u8>()
					.add(offset)
					.cast::<u32>()
					.read_unaligned()
			},
			value,
			"offset {offset:x}"
		);
	}
}

#[derive(Default)]
struct Layout(Vec<(usize, u32)>, Vec<(usize, u8)>);

impl Layout {
	fn from_css(css: &ComputedStyle) -> Self {
		let mut words = Vec::new();
		paint::compile(css, &mut words);
		for (start, props) in [
			(
				0x140,
				&[P::PaddingTop, P::PaddingRight, P::PaddingBottom, P::PaddingLeft][..],
			),
			(0x160, &[P::ColumnGap, P::RowGap]),
			(
				0x1d8,
				&[
					P::Width,
					P::Height,
					P::MinWidth,
					P::MinHeight,
					P::MaxWidth,
					P::MaxHeight,
				],
			),
			(
				0x208,
				&[
					P::MarginTop,
					P::MarginRight,
					P::MarginBottom,
					P::MarginLeft,
					P::FlexBasis,
				],
			),
		] {
			for (i, &prop) in props.iter().enumerate() {
				let offset = start + i * 8;
				let (tag, value) = match css.get(prop) {
					Some(Value::Length(Length::Px(v))) => (0, *v),
					Some(Value::Length(Length::Rem(v))) => (1, *v),
					Some(Value::Length(Length::Percent(v))) => (2, *v / 100.),
					Some(Value::Auto) if start >= 0x1d8 => {
						words.push((offset, u32::MAX));
						continue;
					}
					Some(Value::None) if matches!(prop, P::MaxWidth | P::MaxHeight) => {
						words.push((offset, u32::MAX));
						continue;
					}
					_ => continue,
				};
				if value.is_finite() && (value >= 0. || (0x208..0x228).contains(&offset)) {
					words.extend([(offset, tag), (offset + 4, value.to_bits())]);
				}
			}
		}
		for (offset, prop) in [(0x260, P::FlexGrow), (0x264, P::FlexShrink)] {
			if let Some(Value::Number(v)) = css.get(prop)
				&& v.is_finite()
				&& *v >= 0.
			{
				words.push((offset, v.to_bits()));
			}
		}
		let mut bytes = Vec::new();
		for (offset, property, keywords) in [
			(0x26f, P::Display, &[("block", 0), ("flex", 1)][..]),
			(
				0x270,
				P::FlexDirection,
				&[("row", 0), ("column", 1), ("row-reverse", 2), ("column-reverse", 3)],
			),
			(
				0x271,
				P::AlignItems,
				&[("flex-start", 2), ("flex-end", 3), ("center", 4), ("stretch", 6)],
			),
			(
				0x274,
				P::JustifyContent,
				&[
					("flex-start", 2),
					("flex-end", 3),
					("center", 4),
					("space-between", 6),
					("space-evenly", 7),
					("space-around", 8),
				],
			),
		] {
			match css.get(property) {
				Some(Value::None) if property == P::Display => bytes.push((offset, 3)),
				Some(Value::Keyword(name)) => {
					if let Some((_, value)) = keywords.iter().find(|(key, _)| key == name) {
						bytes.push((offset, *value));
					}
				}
				_ => {}
			}
		}
		Self(words, bytes)
	}
}

#[derive(Default)]
struct Cache {
	version: usize,
	styles: HashMap<Vec<Scope>, Layout>,
}
thread_local! { static CACHE: RefCell<Cache> = RefCell::default(); }

type Compute = unsafe extern "system" fn(*mut u8, *const u8, usize, usize, usize, usize) -> *mut u8;

unsafe extern "system" fn compute(
	out: *mut u8,
	element: *const u8,
	a: usize,
	b: usize,
	window: usize,
	app: usize,
) -> *mut u8 {
	let original: Compute = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
	let result = unsafe { original(out, element, a, b, window, app) };
	if result == out && !out.is_null() && !element.is_null() {
		let _ = std::panic::catch_unwind(|| unsafe { refine(out, element, window, a) });
	}
	result
}

fn copy_local(addr: usize, dst: &mut [u8]) -> Option<()> {
	use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
	let mut read = 0;
	let ok = unsafe {
		ReadProcessMemory(
			GetCurrentProcess(),
			addr as _,
			dst.as_mut_ptr().cast(),
			dst.len(),
			&mut read,
		)
	};
	(ok != 0 && read == dst.len()).then_some(())
}

fn word(bytes: &[u8], offset: usize) -> usize {
	usize::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

fn label(raw: &[u8]) -> Option<String> {
	let mut buf = [0; 128];
	let bytes = match raw[0] {
		n @ 1..=23 => &raw[1..=n as usize],
		tag @ (24 | 25) => {
			let len = word(raw, 16);
			if !(1..=buf.len()).contains(&len) {
				return None;
			}
			let ptr = word(raw, 8);
			if tag == 24 {
				let section = LITERALS.get()?;
				let start = ptr.checked_sub(section.as_ptr() as usize)?;
				section.get(start..start.checked_add(len)?)?
			} else {
				copy_local(ptr.checked_add(16)?, &mut buf[..len])?;
				&buf[..len]
			}
		}
		_ => return None,
	};
	let text = std::str::from_utf8(bytes).ok()?;
	(!text.chars().any(char::is_control)).then(|| text.to_owned())
}

fn decode(raw: &[u8], depth: usize) -> Option<Scope> {
	if raw.len() != 40 || depth > 8 {
		return None;
	}
	match raw[0] {
		// View and focus handles can change across layout and paint. Retain their
		// position as an unnamed scope, not their transient per-pass identity.
		// UUIDs and opaque anchors can distinguish otherwise identical rows.
		3 | 9 => {
			let payload = match raw[0] {
				3 => &raw[1..17],
				_ => &raw[1..21],
			};
			Some(Scope {
				private_id: Some(inspector::private_key(&(raw[0], payload))),
				..Default::default()
			})
		}
		1 => Some(Scope {
			index: Some(word(raw, 8) as u64),
			..Default::default()
		}),
		2 => Some(Scope::named(&label(&raw[8..])?)),
		5 => Some(Scope {
			index: Some(word(raw, 8) as u64),
			..Scope::named(&label(&raw[16..])?)
		}),
		8 => {
			let mut parent = [0; 40];
			copy_local(word(raw, 8).checked_add(16)?, &mut parent)?;
			Some(Scope {
				parent_id: decode(&parent, depth + 1)?.key(),
				..Scope::named(&label(&raw[16..])?)
			})
		}
		_ => None,
	}
}

fn request_path(window: usize, id: usize, allow_anonymous: bool) -> Option<(Vec<Scope>, bool)> {
	let mut leaf = [0; 40];
	copy_local(id, &mut leaf)?;
	// Verified against Option<ElementId> in id_encodings_and_spilled_paths.
	let anonymous = leaf[0] == u8::MAX && allow_anonymous;
	let own = if anonymous { None } else { Some(decode(&leaf, 0)?) };
	let stack = window.checked_add(0x3c60)?;
	let mut header = [0; 8];
	copy_local(stack.checked_add(0x500)?, &mut header)?;
	let count = word(&header, 0);
	let (addr, len) = if count > 32 {
		let mut spill = [0; 16];
		copy_local(stack, &mut spill)?;
		(word(&spill, 0), word(&spill, 8))
	} else {
		(stack, count)
	};
	if !(1..=128).contains(&len) {
		return None;
	}
	let mut data = vec![0; len * 40];
	copy_local(addr, &mut data)?;
	let mut path = Vec::with_capacity(len);
	for item in data.chunks_exact(40) {
		path.push(decode(item, 0).unwrap_or_default());
	}
	(anonymous || path.last() == own.as_ref()).then_some((path, anonymous))
}

#[cfg(all(test, feature = "native-gpui-tests"))]
#[test]
fn id_encodings_and_spilled_paths() {
	use gpui::ElementId as Id;
	let anchor = Id::OpaqueId([37; 20]);
	let mut raw = [0; 40];
	copy_local(&raw const anchor as usize, &mut raw).unwrap();
	assert_eq!(raw[0], 9);
	assert_eq!(&raw[1..21], &[37; 20]);
	let none: Option<Id> = None;
	assert_eq!(unsafe { *(&raw const none).cast::<u8>() }, u8::MAX);
	let ids = [
		Id::Name("root".into()),
		Id::Integer(7),
		Id::NamedInteger("item".into(), 9),
		Id::NamedChild(std::sync::Arc::new(Id::Integer(3)), "badge".into()),
		Id::Name(String::from("a-long-generated-element-label").into()),
	];
	assert_eq!(std::mem::size_of::<Id>(), 40);
	let mut stack = [0u8; 0x508];
	let window = stack.as_ptr() as usize - 0x3c60;
	let addr = ids.as_ptr() as usize;
	copy_local(addr, &mut stack[..200]).unwrap();
	stack[0x500] = 5;
	let path = request_path(window, addr + 160, false).unwrap().0;
	assert_eq!(
		path.iter().map(|s| s.key().unwrap()).collect::<Vec<_>>(),
		["root", "7", "item-9", "3-badge", "a-long-generated-element-label"]
	);
	assert!(request_path(window, addr, false).is_none());
	let empty = &raw const none as usize;
	assert!(request_path(window, empty, false).is_none());
	let (inherited, anonymous) = request_path(window, empty, true).unwrap();
	assert!(anonymous);
	assert_eq!(inherited, path);
	let long = vec![Id::Integer(42); 37];
	stack[0x500] = 64;
	stack[..8].copy_from_slice(&(long.as_ptr() as usize).to_le_bytes());
	stack[8..16].copy_from_slice(&long.len().to_le_bytes());
	assert_eq!(request_path(window, long.as_ptr() as usize, false).unwrap().0.len(), 37);
}

// Phoenix scrolls cached list content within the native viewport. Match
// that viewport to the visible panel before GPUI calculates the scroll range.
#[derive(Default)]
struct Navigation {
	bottom: f32,
	account: f32,
}

impl Navigation {
	fn padding(&self, native: f32, gutter: u32) -> Option<f32> {
		if self.account <= 0. || self.account >= self.bottom || gutter == 0 {
			return None;
		}
		Some(native.max(self.bottom - self.account + gutter as f32))
	}
}
thread_local! { static NAV: RefCell<Navigation> = RefCell::new(Navigation::default()); }

#[test]
fn native_navigation_reserves_account_and_gutter() {
	let mut nav = Navigation::default();
	assert_eq!(nav.padding(50., 10), None);
	nav.bottom = 873.;
	nav.account = 807.;
	assert_eq!(nav.padding(50., 10), Some(76.));
	assert_eq!(nav.padding(80., 10), Some(80.));
	nav.account = 650.;
	assert_eq!(nav.padding(50., 7), Some(230.));
	assert_eq!(nav.padding(50., 0), None);
}

unsafe fn refine(out: *mut u8, element: *const u8, window: usize, hitbox: usize) {
	let Some((mut path, anonymous)) = request_path(
		window,
		element as usize + 0x3c8,
		unsafe { paint::has_color(out) } || (hitbox != 0 && inspector::observing()),
	) else {
		return;
	};
	if anonymous {
		path.push(Scope {
			anonymous: true,
			..Default::default()
		});
	}
	let _ = CACHE.try_with(|cell| {
		let Ok(mut cache) = cell.try_borrow_mut() else { return };
		let version = VERSION.load(Ordering::Acquire);
		if version != cache.version {
			cache.styles.clear();
			cache.version = version;
		}
		if cache.styles.len() >= 2048 {
			cache.styles.clear();
		}
		let key = inspector::key(window, &path);
		let entry = match cache.styles.entry(path) {
			std::collections::hash_map::Entry::Occupied(e) => e,
			std::collections::hash_map::Entry::Vacant(e) => {
				let Some(css) = crate::style::layout_css(e.key()) else {
					return;
				};
				let layout = Layout::from_css(&css);
				if !layout.0.is_empty() || !layout.1.is_empty() {
					crate::d3d::log_line(&format!(
						"native layout: depth={} indexed={} words={} bytes={}",
						e.key().len(),
						e.key().iter().any(|s| s.index.is_some()),
						layout.0.len(),
						layout.1.len()
					));
				}
				e.insert_entry(layout)
			}
		};
		let layout = entry.get();
		if anonymous {
			// Never copy the container's box, opacity or layout onto anonymous foregrounds.
			if unsafe { paint::has_color(out) } {
				unsafe { paint::inherit_color(out, &layout.0) };
			}
			if key != 0 && hitbox != 0 {
				unsafe { inspector::anonymous(window, entry.key(), out, hitbox) };
			}
			return;
		}
		if let Some(name) = entry.key().last().and_then(|id| id.name.as_deref()) {
			unsafe {
				settings::appearance(name, out);
			}
		}
		for &(offset, word) in &layout.0 {
			if offset + 4 <= STYLE_SIZE {
				unsafe { out.add(offset).cast::<u32>().write_unaligned(word) };
			}
		}
		for &(offset, byte) in &layout.1 {
			if offset < STYLE_SIZE {
				unsafe { out.add(offset).write(byte) };
			}
		}
		if let Some(name) = entry.key().last().and_then(|s| s.name.as_deref()) {
			crate::background::observe_view(name);
			if matches!(name, "chat-messages-section" | "empty-message-header" | "chat-item" | "chat-rows" | "friends-main") {
				let bounds = if name == "chat-messages-section" && hitbox != 0 {
					inspector::rect(hitbox, std::mem::offset_of!(gpui::Hitbox, bounds))
				} else { None };
				crate::background::welcome_role(name, bounds);
			}
			if name == "user-panels-host" && hitbox != 0
				&& let Some(bounds) = inspector::rect(hitbox, std::mem::offset_of!(gpui::Hitbox, bounds))
			{
				crate::background::account_bounds(bounds);
				NAV.with_borrow_mut(|n| n.account = bounds[1]);
			}
			if name == "workspace" && hitbox != 0
				&& let Some([_, y, _, h]) = inspector::rect(hitbox, std::mem::offset_of!(gpui::Hitbox, bounds))
			{
				NAV.with_borrow_mut(|n| n.bottom = y + h);
			}
			if name == "channels"
				&& entry.key().iter().any(|id| id.name.as_deref() == Some("sidebar-nav"))
				&& let Some(panel) = crate::style::surface_style("sidebar-panel", 0)
			{
				let offset = std::mem::offset_of!(gpui::Style, padding.bottom);
				let field = unsafe { out.add(offset) };
				if unsafe { field.cast::<u32>().read_unaligned() } == 0 {
					let value = unsafe { field.add(4).cast::<f32>() };
					let native = unsafe { value.read_unaligned() };
					let gutter = panel.margins[2].saturating_add(panel.padding[2]);
					if let Some(px) = NAV.with_borrow(|n| n.padding(native, gutter)) {
						unsafe { value.write_unaligned(px) };
					}
				}
			}
			if name != "us-Developer"
				|| entry
					.key()
					.iter()
					.any(|id| id.name.as_deref() == Some("user-settings-sidebar-scroller"))
			{
				settings::observe(name, hitbox, out);
			}
		}
		unsafe { inspector::observe(window, key, entry.key(), out, hitbox) };
	});
}

pub(super) fn install(base: *const u8, image: &crate::anchors::Image<'static>) -> Result<(), String> {
	let exe = std::env::current_exe().map_err(|e| e.to_string())?;
	let dir = exe.with_file_name("bd-layout-themes");
	if !dir.is_dir() {
		return Err("no opt-in theme directory".into());
	}
	let mut file = std::fs::File::open(&exe).map_err(|e| e.to_string())?;
	let mut hash = Sha256::new();
	std::io::copy(&mut file, &mut hash).map_err(|e| e.to_string())?;
	if format!("{:x}", hash.finalize()) != IMAGE {
		return Err("unverified Phoenix build".into());
	}
	let section = image
		.sections
		.iter()
		.find(|s| s.name == ".rdata" && !s.exec)
		.ok_or("missing literals")?;
	if !image.functions.iter().any(|&(start, _)| start as usize == COMPUTE) {
		return Err("missing style function".into());
	}
	LITERALS.set(section.bytes).map_err(|_| "already configured")?;
	THEMES.set(dir).map_err(|_| "already configured")?;
	settings::init();
	crate::style::refresh();
	unsafe { crate::hook::detour(base as usize + COMPUTE, compute as *const () as usize, &ORIGINAL) }?;
	if let Err(error) = inspector::start() {
		crate::d3d::log_line(&format!("native inspector: {error}"));
	}
	Ok(())
}
