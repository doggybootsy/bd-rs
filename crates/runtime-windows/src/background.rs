//! Window background image (prototype).
//!
//! No shaders: before opaque fills, each uncovered window region receives a
//! pre-scaled picture into the render target with `CopySubresourceRegion`. A theme then makes
//! the panels translucent (`background-color` with alpha) and the picture shows through.
//!
//! The picture is `background.png`, `.jpg` or `.jpeg` in `%APPDATA%\BetterDiscord Phoenix`,
//! or the file named by `BD_BACKGROUND`.
use crate::d3d::log_line;
use crate::damage::{Coverage, clipped, window_region};
use crate::panels::{Backdrops, Cards, Fill, Sprite};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static PENDING: AtomicBool = AtomicBool::new(false);
static SHADE: AtomicU32 = AtomicU32::new(0);
static ACCOUNT_TOP: AtomicU32 = AtomicU32::new(0);
#[derive(Default)]
struct Welcome {
	viewport: Option<[f32; 4]>,
	empty: bool,
	icon: Option<(f32, f32)>,
}

impl Welcome {
	fn observe(&mut self, role: &str, bounds: Option<[f32; 4]>) {
		match role {
			"chat-messages-section" if bounds.is_some() => {
				if self.viewport != bounds { self.icon = None; }
				self.viewport = bounds;
			}
			"empty-message-header" => self.empty = true,
			"friends-main" | "chat-item" | "chat-rows" => *self = Self::default(),
			_ => {}
		}
	}

	// The channel emblem is the largest circle at the leading edge.
	// Smaller icons in subsequent partial draws must not move the panel.
	fn icon(&mut self, [x, y, w, h]: [f32; 4], radius: f32) {
		let Some([left, top, width, height]) = self.viewport else { return };
		if self.empty && w > 0. && w == h && radius >= w / 2. - 1.
			&& x >= left && x - left < w && x + w <= left + width
			&& y >= top && y + h < top + height
			&& self.icon.is_none_or(|(_, size)| w >= size)
		{
			self.icon = Some((y, w));
		}
	}

	fn rect(&self, padding: u32) -> Option<[u32; 4]> {
		let [x, y, w, h] = self.viewport?;
		let top = (self.icon?.0 - padding as f32).max(y);
		Some([x, top, x + w, y + h].map(|v| v.round() as u32))
	}
}

#[test]
fn welcome_covers_the_emblem_and_actions_without_tinting_history() {
	let mut state = Welcome::default();
	state.observe("chat-messages-section", Some([370., 82., 826., 713.]));
	state.observe("empty-message-header", None);
	state.icon([386., 553., 68., 68.], 34.);
	state.icon([386., 671., 20., 20.], 10.);
	assert_eq!(state.rect(20), Some([370, 533, 1196, 795]));
	state.observe("chat-messages-section", Some([370., 82., 810., 600.]));
	assert_eq!(state.rect(20), None);
	state.icon([386., 90., 68., 68.], 34.);
	assert_eq!(state.rect(20), Some([370, 82, 1180, 682]));
	state.observe("chat-item", None);
	assert_eq!(state.rect(20), None);
}

thread_local! { static WELCOME: RefCell<Welcome> = RefCell::new(Welcome::default()); }

#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
pub(crate) fn welcome_role(role: &str, bounds: Option<[f32; 4]>) {
	WELCOME.with_borrow_mut(|state| state.observe(role, bounds));
}

pub(crate) fn welcome_icon(bounds: [f32; 4], radius: f32) {
	WELCOME.with_borrow_mut(|state| state.icon(bounds, radius));
}

static FRIENDS_RECT: Mutex<Option<[u32; 4]>> = Mutex::new(None);

#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
pub(crate) fn account_bounds([_, y, _, _]: [f32; 4]) {
	ACCOUNT_TOP.store(y.round() as u32, Ordering::Relaxed);
}

pub(crate) fn bake_friends([x, y, w, h]: [f32; 4]) -> bool {
	if !SEPARATED.load(Ordering::Relaxed) { return false; }
	let rect = [x, y, x + w, y + h].map(|v| v.round() as u32);
	*FRIENDS_RECT.lock().unwrap() = Some(rect);
	true
}

static FRIENDS: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_friends() -> bool {
	FRIENDS.load(Ordering::Relaxed)
}

#[cfg(all(target_arch = "x86_64", feature = "phoenix-layout"))]
pub(crate) fn observe_view(name: &str) {
	let friends = match name {
		"friends-main" => true,
		"chat-messages-section" | "channel-header" => false,
		_ => return,
	};
	if FRIENDS.swap(friends, Ordering::Relaxed) != friends {
		*FRIENDS_RECT.lock().unwrap() = None;
		log_line(&format!("background: native Friends surfaces={friends}"));
	}
}

static SEPARATED: AtomicBool = AtomicBool::new(false);
static ROOT: Mutex<(u32, u32)> = Mutex::new((0, 0));

fn schedule_refresh(needed: bool) {
	static DIRTY: AtomicBool = AtomicBool::new(false);
	DIRTY.store(needed, Ordering::Release);
	if !needed { return; }
	static PENDING_REFRESH: std::sync::OnceLock<std::sync::mpsc::SyncSender<()>> = std::sync::OnceLock::new();
	let sender = PENDING_REFRESH.get_or_init(|| {
		let (sender, receiver) = std::sync::mpsc::sync_channel(1);
		std::thread::spawn(move || while receiver.recv().is_ok() {
			while receiver.recv_timeout(std::time::Duration::from_millis(35)).is_ok() {}
			if DIRTY.swap(false, Ordering::AcqRel) {
				crate::hover::event(|| "card refresh".to_string());
				crate::cursor::refresh(true);
			}
		});
		sender
	});
	let _ = sender.try_send(());
}

thread_local! {
	static COMPOSER: Cell<Option<[u32; 2]>> = const { Cell::new(None) };
	static IMAGES: RefCell<Vec<Sprite>> = const { RefCell::new(Vec::new()) };
	static MESSAGE_RECTS: RefCell<Vec<[u32; 4]>> = const { RefCell::new(Vec::new()) };
	static FRAME_PAINTED: RefCell<BTreeMap<usize, Coverage>> = const { RefCell::new(BTreeMap::new()) };
	static UPLOAD_PANELS: Cell<Panels> = const { Cell::new(Panels::EMPTY) };
	static FIRST_DRAW: Cell<bool> = const { Cell::new(false) };
	static DRAW_CONSTANTS: Cell<(usize, [u32; 2], u32)> = const { Cell::new((0, [0; 2], 0)) };
}

fn padded_damage(scissor: Option<[i32; 4]>, width: u32, height: u32) -> bool {
	scissor.is_some_and(|[left, top, right, bottom]| {
		left > 0 && top > 0 && right > left && bottom > top && (right as u32) < width && (bottom as u32) < height
	})
}

pub fn draw_constants(context: *mut c_void, dimensions: [u32; 2], offset: u32) {
	FIRST_DRAW.set(true);
	DRAW_CONSTANTS.set((context as usize, dimensions, offset));
	FRAME_PAINTED.with_borrow_mut(BTreeMap::clear);
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Panels([Option<([u32; 4], f32)>; 3], Option<u32>, Option<u32>);

static PANELS: Mutex<Panels> = Mutex::new(Panels::EMPTY);

impl Panels {
	// Resize damage can contain only the newly exposed strip. Move cached
	// bottom/right anchors before either clipping or wallpaper composition.
	fn resized(mut self, [old_w, old_h]: [u32; 2], [w, h]: [u32; 2]) -> Self {
		if old_w == 0 || old_h == 0 || w == 0 || h == 0 { return Self::EMPTY; }
		let bottom = |y: u32| h.saturating_sub(old_h.saturating_sub(y));
		let right = |x: u32| w.saturating_sub(old_w.saturating_sub(x));
		for (i, entry) in self.0.iter_mut().enumerate() {
			let Some((rect, _)) = entry else { continue };
			rect[3] = bottom(rect[3]);
			if i == 2 { rect[0] = right(rect[0]); }
			if i != 0 { rect[2] = right(rect[2]); }
			if rect[2] <= rect[0] || rect[3] <= rect[1] { *entry = None; }
		}
		self.1 = self.1.map(bottom);
		self.2 = self.2.map(bottom);
		self
	}

	// Use the measured main column, including on partial uploads where the
	// parent quad is absent. The Friends body starts below its native header.
	pub fn friends_column(&self) -> Option<[u32; 4]> {
		if !FRIENDS.load(Ordering::Relaxed) { return None; }
		self.0[1].or_else(|| PANELS.lock().ok()?.0[1]).map(|(rect, _)| rect)
	}

	const EMPTY: Self = Self([None; 3], None, None);

	fn bounds(&self, width: u32, height: u32) -> Option<[[u32; 4]; 6]> {
		let ([rail, top, chat, _], _) = self.0[0]?;
		let members = self.0[2].map_or(width, |(rect, _)| rect[0]);
		let body = self.0[2].map_or(top + 49, |(rect, _)| rect[1]);
		let controls = self.1.unwrap_or(height);
		Some([
			[0, 0, width, top],
			[0, top, rail, controls],
			[rail, top, chat, controls],
			[chat, top, width, body],
			[chat, body, members, self.2.unwrap_or(height)],
			[members, body, width, height],
		])
	}

	pub fn record(&mut self, id: &str, bounds: [f32; 4], lightness: f32, alpha: f32) -> bool {
		let separated = SEPARATED.load(Ordering::Relaxed);
		if separated {
			match id {
				"user-panels" => self.1 = Some(bounds[1].round() as u32),
				"composer-edge" => self.2 = Some(bounds[1].round() as u32),
				_ => {}
			}
		}
		let index = match id {
			"sidebar-nav" => 0,
			"chat-messages-section" => 1,
			"members-list" => 2,
			_ => return false,
		};
		if (!separated && SHADE.load(Ordering::Relaxed) == 0) || lightness != 0.0 || !(0.0..1.0).contains(&alpha) {
			return false;
		}
		let [left, top, width, height] = bounds;
		let rect = [left, top, left + width, top + height].map(|value| value.round() as u32);
		if self.0[index].is_none_or(|(old, _)| rect[1] <= old[1]) {
			self.0[index] = Some((rect, alpha));
		}
		true
	}

	pub fn publish(mut self) {
		let cached = PANELS.lock().unwrap().1;
		self.include_account(cached.unwrap_or_else(|| ACCOUNT_TOP.load(Ordering::Relaxed)));
		UPLOAD_PANELS.set(self);
	}

	fn include_account(&mut self, top: u32) {
		// The panel can already have a translucent native fill, so the opaque
		// quad pass alone cannot reliably identify the account boundary.
		if self.1.is_none() && top > 0 && self.0[0].is_some_and(|([_, y, _, bottom], _)| y < top && top < bottom) {
			self.1 = Some(top);
		}
	}

	fn resolve(self, candidate: Self, damage: [u32; 4], size: [u32; 2]) -> Self {
		if candidate.0[0].is_none() || candidate.0[1].is_none() {
			return self;
		}
		if self.0[0].is_none() || damage == [0, 0, size[0], size[1]] {
			return candidate;
		}
		let covered = |([left, top, right, bottom], _): ([u32; 4], f32)| {
			damage[0] <= left && damage[1] <= top && damage[2] >= right && damage[3] >= bottom
		};
		Self(std::array::from_fn(|index| {
			let old = self.0[index];
			let new = candidate.0[index];
			if old.is_none_or(covered) && new.is_none_or(covered) { new } else { old }
		}), self.1, self.2)
	}

	fn region(&self, column: u32, row: u32) -> usize {
		self.0.iter().rposition(|entry| entry.is_some_and(|([left, top, right, bottom], _)| {
			(left..right).contains(&column) && (top..bottom).contains(&row)
		})).unwrap_or(3)
	}

	fn levels(&self, root: f32, tint: [u8; 3]) -> [[[u8; 256]; 3]; 4] {
		std::array::from_fn(|index| {
			let alpha = self.0.get(index).copied().flatten().map_or(0.0, |(_, alpha)| alpha);
			tint.map(|channel| std::array::from_fn(|value| {
				((value as f32 * (1.0 - root) + channel as f32 * root) * (1.0 - alpha)).round() as u8
			}))
		})
	}
}

// Keep the GPU texture alive through the copy even if another render
// context evicts its cache entry during a resize.
struct WallpaperTexture(usize);
impl Drop for WallpaperTexture {
	fn drop(&mut self) {
		unsafe { release(self.0 as *mut c_void) };
	}
}

struct Scaled {
	welcome: Option<([u32; 4], Fill)>,
	friends_body: Option<([u32; 4], Fill)>,
	wallpaper: Option<PathBuf>,
	card_style: Option<Fill>,
	cards: Option<Cards>,
	backdrops: Backdrops,
	tint: [u8; 3],
	panels: Panels,
	device: usize,
	shade: u32,
	width: u32,
	height: u32,
	format: u32,
	texture: std::sync::Arc<WallpaperTexture>,
}

impl Scaled {
	unsafe fn refresh_cards(&mut self, context: *mut c_void, damage: [u32; 4]) {
		let Some(cards) = &mut self.cards else { return };
		cards.follow_composer(COMPOSER.get(), damage);
		let pixels = IMAGES.with_borrow(|images| MESSAGE_RECTS.with_borrow(|rects| cards.render(images, rects, damage, FORMATS_BGRA.contains(&self.format))));
		if let Some(needed) = cards.refresh.take() { schedule_refresh(needed); }
		let Some(pixels) = pixels else { return };
		let [left, top, right, bottom] = cards.area;
		let region = [left, top, 0, right, bottom, 1];
		unsafe {
			let update: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *const c_void, *const c_void, u32, u32) = std::mem::transmute(slot(context, 48));
			update(context, self.texture.0 as *mut c_void, 0, region.as_ptr().cast(), pixels.as_ptr().cast(), (right - left) * 4, 0);
		}
	}
}

pub fn message_rects(rects: Vec<[u32; 4]>) {
	MESSAGE_RECTS.set(rects);
}

pub fn composer(bounds: Option<[u32; 2]>) {
	COMPOSER.set(bounds);
}

pub fn images(words: &[u32]) {
	IMAGES.with_borrow_mut(|images| {
		images.clear();
		for element in words.chunks_exact(24) {
			if let Some(sprite) = Sprite::read(element) { images.push(sprite); }
		}
	});
}

struct State {
	wallpaper: Option<PathBuf>,
	backdrops: Option<Backdrops>,
	tint: [u8; 3],
	source: Option<image::RgbaImage>,
	loaded: bool,
	scaled: Vec<Scaled>,
}

static STATE: Mutex<State> = Mutex::new(State { wallpaper: None, backdrops: None, tint: [0; 3], source: None, loaded: false, scaled: Vec::new() });

const FORMATS_BGRA: [u32; 3] = [87, 90, 91];
const FORMATS_RGBA: [u32; 3] = [27, 28, 29];

/// A sibling image follows the enabled stylesheet. A disabled-by-default
/// file still has the same companion when explicitly enabled in Settings.
fn companion(sheet: &std::path::Path, ext: &str) -> Option<PathBuf> {
	let name = sheet.file_name()?.to_str()?;
	let stem = name.strip_suffix(".disabled").unwrap_or(name).strip_suffix(".theme.css")?;
	Some(sheet.with_file_name(format!("{stem}.{ext}")))
}

pub(crate) fn select_wallpaper<'a>(sheets: impl DoubleEndedIterator<Item = &'a std::path::Path>) {
	let path = sheets.rev().find_map(|sheet| {
		["png", "jpg", "jpeg"].into_iter().filter_map(|ext| companion(sheet, ext)).find(|p| p.is_file())
	});
	let mut state = STATE.lock().unwrap();
	if path != state.wallpaper {
		state.wallpaper = path;
		state.source = None;
		state.loaded = false;
	}
}

#[test]
fn companion_follows_theme_enablement() {
	use std::path::Path;
	for name in ["example.native.theme.css", "example.native.theme.css.disabled"] {
		assert_eq!(companion(Path::new(name), "png").unwrap(), Path::new("example.native.png"));
	}
	assert!(companion(Path::new("custom.css"), "png").is_none());
}

fn picture_path() -> Option<PathBuf> {
	if let Some(path) = std::env::var_os("BD_BACKGROUND") {
		return Some(PathBuf::from(path));
	}
	let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("BetterDiscord Phoenix");
	["background.png", "background.jpg", "background.jpeg"].iter().map(|n| dir.join(n)).find(|p| p.exists())
}

fn load(state: &mut State) {
	if state.loaded {
		return;
	}
	state.loaded = true;
	let Some(path) = state.wallpaper.clone().or_else(picture_path) else { return };
	match image::open(&path) {
		Ok(img) => {
			log_line(&format!("background: loaded {} ({}x{})", path.display(), img.width(), img.height()));
			state.source = Some(img.to_rgba8());
		}
		Err(error) => log_line(&format!("background: cannot read {}: {error}", path.display())),
	}
}

/// Called when a frame's root quad is uploaded.
pub fn root_uploaded(w: f32, h: f32) {
	read_skip();
	DRAW_NO.store(0, Ordering::Relaxed);
	TRACE_FRAMES.fetch_add(1, Ordering::Relaxed);
	TRACE_DRAWS.store(0, Ordering::Relaxed);
	let backdrops = Backdrops::from_theme();
	let (shade, tint) = crate::style::node_style("root", 0)
		.filter(|style| style.has_fill && style.hsla[3] > 0.0 && (style.hsla[3] < 1.0 || backdrops.active()))
		.map_or((0, [0; 3]), |style| (style.hsla[3].to_bits(), style.rgb));
	let mut state = STATE.lock().unwrap();
	let solid = shade == 1.0f32.to_bits();
	if !solid { load(&mut state); }
	if solid || state.source.is_some() {
		SEPARATED.store(backdrops.active(), Ordering::Relaxed);
		state.backdrops = Some(backdrops);
		state.tint = tint;
		SHADE.store(shade, Ordering::Relaxed);
		let mut root = ROOT.lock().unwrap();
		let size = (w as u32, h as u32);
		if *root != size {
			let mut panels = PANELS.lock().unwrap();
			*panels = panels.resized([root.0, root.1], [size.0, size.1]);
			*root = size;
		}
		PENDING.store(true, Ordering::Release);
	} else {
		SEPARATED.store(false, Ordering::Relaxed);
		SHADE.store(0, Ordering::Relaxed);
		PENDING.store(false, Ordering::Release);
	}
}

pub fn list_clips() -> Option<crate::panels::ListClips> {
	if !SEPARATED.load(Ordering::Relaxed) { return None; }
	let backdrops = STATE.lock().ok()?.backdrops?;
	let (width, height) = *ROOT.lock().ok()?;
	let current = *PANELS.lock().ok()?;
	let upload = UPLOAD_PANELS.get();
	let layout = if upload.0[0].is_some() && upload.0[1].is_some() && upload.1.is_some() && upload.2.is_some() { upload } else { current };
	let members = upload.0[2].or(layout.0[2]);
	let mut bounds = layout.bounds(width, height).or_else(|| upload.bounds(width, height)).or_else(|| {
		// During a list-only redraw the navigation and chat surfaces may
		// both be absent. Empty bounds disable their clips for this upload.
		members.map(|_| [[0; 4]; 6])
	})?;
	if let Some([origin, span]) = COMPOSER.get() {
		let left = bounds[4][0];
		let edge = origin.saturating_add(span).saturating_add(origin.saturating_sub(left));
		if origin > left && edge <= width {
			bounds[4][2] = edge;
			// A member list can be uploaded separately from the composer.
			// Prefer its own measured viewport to an inferred chat edge.
			if layout.0[2].is_none() { bounds[5][0] = edge; }
		}
	}
	if let Some((rect, _)) = members {
		bounds[5] = rect;
	}
	let friends = FRIENDS.load(Ordering::Relaxed);
	if friends {
		static FIRST: std::sync::Once = std::sync::Once::new();
		FIRST.call_once(|| log_line(&format!("background: Friends navigation bounds {:?}", bounds[2])));
	}
	Some(backdrops.for_view(friends).list_clips(bounds))
}

pub fn baked_fill(id: &str, lightness: f32, alpha: f32) -> bool {
	let shade = SHADE.load(Ordering::Relaxed);
	shade != 0 && matches_shade(id, lightness, alpha, shade)
}

fn matches_shade(id: &str, lightness: f32, alpha: f32, shade: u32) -> bool {
	alpha.to_bits() == shade && (id == "root" || (alpha < 1.0 && lightness == 0.0 && matches!(id, "sidebar-nav" | "members-list" | "chat-messages-section")))
}

#[cfg(test)]
fn shade_table(alpha: f32) -> [u8; 256] {
	Panels::default().levels(alpha, [0; 3])[3][0]
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn resize_strips_move_cached_anchors_before_a_full_paint() {
		let original = Panels([Some(([73, 33, 370, 752], 0.)), Some(([370, 33, 1254, 752], 0.)),
			Some(([989, 82, 1254, 752], 0.))], Some(686), Some(684));
		let mut panel = original;
		let mut previous = [1254, 752];
		for size @ [w, h] in [[1786, 1146], [1197, 922], [1197, 501], [1254, 752]] {
			panel = panel.resized(previous, size).resolve(Panels::EMPTY, [0, h - 10, w, h], size);
			let bounds = panel.bounds(w, h).unwrap();
			assert_eq!(bounds[1][3], h - 66);
			assert_eq!(bounds[2][3], h - 66);
			assert_eq!(bounds[4], [370, 82, w - 265, h - 68]);
			assert_eq!(bounds[5], [w - 265, 82, w, h]);
			previous = size;
		}
		assert!(panel == original);
	}
	#[test]
	fn translucent_account_keeps_the_navigation_boundary_on_redraw() {
		let mut frame = Panels::default();
		frame.0[0] = Some(([73, 33, 370, 873], 0.0));
		frame.0[1] = Some(([370, 32, 1461, 873], 0.0));
		frame.include_account(807);
		for width in [1461, 1463, 1460, 1461] {
			let mut next = frame;
			next.1 = None;
			next.include_account(807);
			frame = frame.resolve(next, [0, 0, width, 873], [width, 873]);
			let bounds = frame.bounds(width, 873).unwrap();
			assert_eq!([bounds[1][3], bounds[2][3]], [807, 807]);
		}
		frame.1 = Some(700);
		frame.include_account(807);
		assert_eq!(frame.1, Some(700));
	}

	#[test]
	fn hover_cannot_relayout_other_panels() {
		let size = [1386, 873];
		let full = Panels([Some(([73, 33, 375, 873], 0.5)), Some(([375, 32, 1386, 873], 0.4)), Some(([1121, 82, 1386, 873], 0.3))], Some(807), Some(807));
		let partial = Panels([full.0[0], Some(([375, 33, 1386, 873], 0.4)), None], None, None);
		assert_eq!(full.bounds(1386, 873).unwrap()[4], [375, 82, 1121, 807]);
		let mut current = full;
		for damage in [[80, 299, 368, 343], [79, 248, 367, 316], [65, 32, 376, 873], [29, 110, 586, 322], [446, 826, 449, 846]].into_iter().cycle().take(1000) {
			current = current.resolve(partial, damage, size);
			assert!(current == full);
		}
		assert!(current.resolve(partial, [1121, 82, 1386, 873], size).0[2].is_none());
		assert!(current.resolve(partial, [0, 0, 1386, 873], size) == partial);
	}

	#[test]
	fn panel_shades_do_not_stack_on_overlapping_chat() {
		let panels = Panels([Some(([73, 33, 375, 800], 0.5)), Some(([375, 33, 1280, 800], 0.4)), Some(([1015, 82, 1280, 800], 0.3))], None, None);
		let tables = panels.levels(0.4, [0; 3]);
		assert_eq!([0, 73, 375, 1015].map(|column| tables[panels.region(column, 100)][0][100]), [60, 30, 36, 42]);
		assert_eq!(tables[panels.region(1015, 81)][0][100], 36);
		let tinted = panels.levels(0.8, [31, 10, 24]);
		assert_eq!(tinted[3].map(|channel| channel[100]), [45, 28, 39]);
	}

	#[test]
	fn blended_avatar_damage_excludes_transparent_sprites() {
		assert!(padded_damage(Some([1, 1, 41, 41]), 1312, 896));
		assert!(padded_damage(Some([43, 1, 83, 41]), 1312, 896));
		assert!(padded_damage(Some([291, 1, 579, 89]), 1312, 896));
		assert!(!padded_damage(Some([0, 0, 38, 38]), 64, 64));
		assert!(!padded_damage(Some([0, 0, 270, 108]), 288, 128));
		assert!(!padded_damage(None, 1312, 896));
	}

	#[test]
	fn clearvision_hover_uses_the_idle_shade() {
		let levels = shade_table(0.4);
		assert_eq!([57, 84, 148].map(|channel| levels[channel]), [34, 50, 89]);
		assert_eq!(shade_table(0.0), std::array::from_fn(|value| value as u8));
	}

	#[test]
	fn repeated_row_damage_keeps_the_same_luminance() {
		let shade = 0.4f32;
		let levels = shade_table(shade);
		let wallpaper = [148, 88, 147, 156, 175, 234, 162];
		let idle = wallpaper.map(|channel| levels[channel]);
		let mut displayed = idle;
		for position in (0..434).chain((0..434).rev()) {
			let row = position / 62;
			displayed[row] = levels[wallpaper[row]];
			for layer in ["root", "chat-messages-section", "sidebar-nav"].into_iter().take(position % 4) {
				if !matches_shade(layer, 0.0, shade, shade.to_bits()) {
					displayed[row] = levels[displayed[row] as usize];
				}
			}
			assert_eq!(displayed, idle);
		}
	}

	#[test]
	fn only_matching_backdrops_skip_the_second_fill() {
		let shade = 0.4f32.to_bits();
		assert!(matches_shade("root", 0.0, 0.4, shade));
		assert!(!matches_shade("bg-primary", 0.0, 0.4, shade));
		assert!(!matches_shade("overlay", 0.0, 0.4, shade));
		assert!(!matches_shade("sidebar-nav", 0.15, 0.4, shade));
		assert!(!matches_shade("sidebar-nav", 0.0, 0.6, shade));
		assert!(matches_shade("root", 0.13, 1.0, 1.0f32.to_bits()));
		assert!(!matches_shade("sidebar-nav", 0.0, 1.0, 1.0f32.to_bits()));
	}
}

unsafe fn slot(object: *mut c_void, index: usize) -> usize {
	unsafe { *(*(object as *const *const usize)).add(index) }
}

unsafe fn release(object: *mut c_void) {
	unsafe {
		if object.is_null() {
			return;
		}
		let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(slot(object, 2));
		f(object);
	}
}

#[repr(C)]
#[derive(Default)]
struct Texture2dDesc {
	width: u32,
	height: u32,
	mips: u32,
	array: u32,
	format: u32,
	sample_count: u32,
	sample_quality: u32,
	usage: u32,
	bind: u32,
	cpu: u32,
	misc: u32,
}

#[repr(C)]
struct SubresourceData {
	data: *const c_void,
	pitch: u32,
	slice: u32,
}

/// Runs in front of every draw call; cheap unless a root quad was just uploaded.
pub unsafe fn before_draw(context: *mut c_void, args: [u32; 4]) -> (bool, Option<BlendState>) {
	unsafe { trace_draw(context, args) };
	let skip = SKIP.load(Ordering::Relaxed);
	let skipped = skip != 0 && (DRAW_NO.fetch_add(1, Ordering::Relaxed) + 1 == skip || skip == 999);
	let restore = if !skipped && PENDING.load(Ordering::Acquire) {
		unsafe { fix_blend(context) }
	} else {
		None
	};
	(!skipped, restore)
}

pub struct BlendState(*mut c_void, [f32; 4], u32);

unsafe fn alpha_blend(context: *mut c_void) -> Option<*mut c_void> {
	unsafe {
		let get_device: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 3));
		let mut device = std::ptr::null_mut();
		get_device(context, &mut device);
		if device.is_null() {
			return None;
		}
		let create: unsafe extern "system" fn(*mut c_void, *const [u32; 66], *mut *mut c_void) -> i32 = std::mem::transmute(slot(device, 20));
		let mut desc = [0u32; 66];
		desc[2..10].copy_from_slice(&[1, 5, 6, 1, 2, 6, 1, 15]);
		let mut blend = std::ptr::null_mut();
		let result = create(device, &desc, &mut blend);
		release(device);
		(result >= 0 && !blend.is_null()).then_some(blend)
	}
}

/// Some of Phoenix's passes (the opaque fills) draw with blending off, which would overwrite the picture
/// with a translucent panel's own colour.
unsafe fn fix_blend(context: *mut c_void) -> Option<BlendState> {
	unsafe {
		let get: unsafe extern "system" fn(*mut c_void, *mut *mut c_void, *mut f32, *mut u32) = std::mem::transmute(slot(context, 91));
		let mut state = std::ptr::null_mut();
		let (mut factor, mut mask) = ([0f32; 4], 0u32);
		get(context, &mut state, factor.as_mut_ptr(), &mut mask);
		let mut enabled = false;
		if !state.is_null() {
			let get_desc: unsafe extern "system" fn(*mut c_void, *mut [u32; 66]) = std::mem::transmute(slot(state, 7));
			let mut desc = [0u32; 66];
			get_desc(state, &mut desc);
			enabled = desc[2] != 0;
			crate::hover::event(|| format!("blend {:?}", &desc[2..10]));
		}
		let first = FIRST_DRAW.replace(false);
		if enabled {
			if first {
				paint(context, true);
			}
			release(state);
			return None;
		}
		if !paint(context, false) {
			release(state);
			return None;
		}
		let Some(blend) = alpha_blend(context) else {
			crate::hover::event(|| "alpha failed".into());
			release(state);
			return None;
		};
		let set: unsafe extern "system" fn(*mut c_void, *mut c_void, *const f32, u32) = std::mem::transmute(slot(context, 35));
		set(context, blend, factor.as_ptr(), mask);
		release(blend);
		crate::hover::event(|| "alpha applied".into());
		Some(BlendState(state, factor, mask))
	}
}

/// Puts back the blend state `fix_blend` replaced.
pub unsafe fn restore_blend(context: *mut c_void, BlendState(state, factor, mask): BlendState) {
	unsafe {
		let set: unsafe extern "system" fn(*mut c_void, *mut c_void, *const f32, u32) = std::mem::transmute(slot(context, 35));
		set(context, state, factor.as_ptr(), mask);
		release(state);
	}
}

static SKIP: AtomicU32 = AtomicU32::new(0);
static DRAW_NO: AtomicU32 = AtomicU32::new(0);

/// Debug: with `BD_TRACE_DRAWS` set, the number in `logs\skip-draw.txt` is a draw index (1-based,
/// counted from each frame's root quad) that is not issued, to find which draw covers the picture.
fn read_skip() {
	static STARTED: AtomicBool = AtomicBool::new(false);
	if std::env::var_os("BD_TRACE_DRAWS").is_none() || STARTED.swap(true, Ordering::Relaxed) {
		return;
	}
	let Some(path) = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("BetterDiscord Phoenix").join("logs").join("skip-draw.txt")) else { return };
	std::thread::spawn(move || {
		loop {
			let value = std::fs::read_to_string(&path).ok().and_then(|t| t.trim().parse::<u32>().ok()).unwrap_or(0);
			if SKIP.swap(value, Ordering::Relaxed) != value {
				log_line(&format!("skip draw {value}"));
				crate::cursor::force_redraw();
			}
			std::thread::sleep(std::time::Duration::from_millis(200));
		}
	});
}

/// The first scissor rect and viewport bound to the context, as (left, top, right, bottom) and (x, y, w, h).
unsafe fn clip_state(context: *mut c_void) -> (Option<[i32; 4]>, [f32; 4]) {
	unsafe {
		let get_scissors: unsafe extern "system" fn(*mut c_void, *mut u32, *mut [i32; 4]) = std::mem::transmute(slot(context, 96));
		let mut count = 4u32;
		let mut rects = [[0i32; 4]; 4];
		get_scissors(context, &mut count, rects.as_mut_ptr());
		let get_viewports: unsafe extern "system" fn(*mut c_void, *mut u32, *mut [f32; 6]) = std::mem::transmute(slot(context, 95));
		let mut vcount = 1u32;
		let mut viewport = [0f32; 6];
		get_viewports(context, &mut vcount, &mut viewport);
		((count > 0).then_some(rects[0]), [viewport[0], viewport[1], viewport[2], viewport[3]])
	}
}

unsafe fn paint(context: *mut c_void, blended: bool) -> bool {
	unsafe {
		let mut painted = false;
		let get_targets: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 89));
		let mut view = std::ptr::null_mut();
		get_targets(context, 1, &mut view, std::ptr::null_mut());
		if view.is_null() {
			return false;
		}
		let get_resource: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(view, 7));
		let mut target = std::ptr::null_mut();
		get_resource(view, &mut target);
		release(view);
		if target.is_null() {
			return false;
		}
		let get_desc: unsafe extern "system" fn(*mut c_void, *mut Texture2dDesc) = std::mem::transmute(slot(target, 10));
		let mut desc = Texture2dDesc::default();
		get_desc(target, &mut desc);
		let (root_w, root_h) = *ROOT.lock().unwrap();
		let (owner, dimensions, offset) = DRAW_CONSTANTS.get();
		if owner == context as usize
			&& dimensions == [desc.width, desc.height].map(|size| (size as f32).to_bits())
			&& desc.sample_count == 1
			&& root_w <= 16384 && root_h <= 16384
			&& (FORMATS_BGRA.contains(&desc.format) || FORMATS_RGBA.contains(&desc.format))
		{
			// One upload can contain several disjoint redraws in the same texture.
			let (scissor, _) = clip_state(context);
			crate::hover::event(|| format!("pass {}x{} {scissor:?} offset {},{} blended {blended}", desc.width, desc.height, offset as i16, (offset >> 16) as i16));
			if (!blended || padded_damage(scissor, desc.width, desc.height))
				&& let Some(bounds) = clipped(scissor, desc.width, desc.height)
				&& let Some((rect, source)) = window_region(bounds, offset, root_w, root_h)
			{
				let key = target as usize;
				let pieces = FRAME_PAINTED.with_borrow(|targets| targets.get(&key).map_or_else(|| vec![rect], |coverage| coverage.uncovered(rect)));
				if pieces.is_empty() {
					painted = true;
				} else if let Some(texture) = scaled_texture(context, root_w, root_h, desc.format, source) {
					crate::hover::event(|| format!("copy {source:?} parts {}", pieces.len()));
					let copy: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, u32, *mut c_void, u32, *const c_void) = std::mem::transmute(slot(context, 46));
					for [left, top, right, bottom] in pieces {
						let start_x = source[0] + (left - rect[0]);
						let start_y = source[1] + (top - rect[1]);
						let region = [start_x, start_y, 0, start_x + (right - left), start_y + (bottom - top), 1];
						copy(context, target, 0, left, top, 0, texture.0 as *mut c_void, 0, region.as_ptr().cast());
					}
					FRAME_PAINTED.with_borrow_mut(|targets| targets.entry(key).or_default().record(rect));
					painted = true;
				}
			}
		}
		release(target);
		painted
	}
}

unsafe fn scaled_texture(context: *mut c_void, width: u32, height: u32, format: u32, damage: [u32; 4]) -> Option<std::sync::Arc<WallpaperTexture>> {
	let card_style = Fill::from_theme("message-card");
	let welcome = WELCOME.with_borrow(|state| {
		state.icon?;
		let fill = Fill::from_theme("welcome-section")?;
		Some((state.rect(fill.top_padding())?, fill))
	});
	let friends_body = if FRIENDS.load(Ordering::Relaxed) {
		let rect = *FRIENDS_RECT.lock().unwrap();
		rect.zip(Fill::from_theme("friends-body"))
	} else { None };
	unsafe {
		let get_device: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 3));
		let mut device = std::ptr::null_mut();
		get_device(context, &mut device);
		if device.is_null() {
			return None;
		}
		release(device);
		let mut state = STATE.lock().unwrap();
		let shade = SHADE.load(Ordering::Relaxed);
		let panels = {
			let mut current = PANELS.lock().unwrap();
			let candidate = UPLOAD_PANELS.get();
			let next = current.resolve(candidate, damage, [width, height]);
			if next != *current {
				crate::hover::event(|| format!("layout {:?} damage {damage:?}", next.0));
				*current = next;
			} else if candidate != next {
				crate::hover::event(|| format!("layout-retained {damage:?}"));
			}
			next
		};
		if damage == [0, 0, width, height] && let Some(bounds) = panels.bounds(width, height) {
			crate::layout::observe(bounds);
		}
		let wallpaper = state.wallpaper.clone();
		let tint = state.tint;
		let friends = FRIENDS.load(Ordering::Relaxed);
		let backdrops = state.backdrops.unwrap_or_default().for_view(friends);
		let card_style = card_style.filter(|_| !friends && panels.2.is_some());
		if let Some(hit) = state.scaled.iter_mut().find(|s| s.welcome == welcome && s.friends_body == friends_body && s.wallpaper == wallpaper && s.device == device as usize && s.width == width && s.height == height && s.format == format && s.shade == shade && s.tint == tint && s.panels == panels && s.backdrops == backdrops && s.card_style == card_style) {
			hit.refresh_cards(context, damage);
			return Some(hit.texture.clone());
		}
		crate::hover::event(|| format!("rebuild {width}x{height}"));
		let (w, h) = (width, height);
		let bgra = FORMATS_BGRA.contains(&format);
		let mut pixels = if shade == 1.0f32.to_bits() {
			let [red, green, blue] = tint;
			let pixel = if bgra { [blue, green, red, 255] } else { [red, green, blue, 255] };
			pixel.repeat((w * h) as usize)
		} else {
			let source = state.source.as_ref()?;
			let scale = (w as f32 / source.width() as f32).max(h as f32 / source.height() as f32);
			let (sw, sh) = (((source.width() as f32 * scale).ceil() as u32).max(w), ((source.height() as f32 * scale).ceil() as u32).max(h));
			let resized = image::imageops::resize(source, sw, sh, image::imageops::FilterType::Triangle);
			let (ox, oy) = ((sw - w) / 2, (sh - h) / 2);
			let tables = panels.levels(f32::from_bits(shade), tint);
			let mut pixels = Vec::with_capacity((w * h * 4) as usize);
			for y in 0..h {
				for x in 0..w {
					let levels = &tables[panels.region(x, y)];
					let pixel = resized.get_pixel(ox + x, oy + y).0;
					let [red, green, blue] = std::array::from_fn(|index| levels[index][pixel[index] as usize]);
					pixels.extend_from_slice(&if bgra { [blue, green, red, 255] } else { [red, green, blue, 255] });
				}
			}
			pixels
		};
		let cards = card_style.or(backdrops.chat()).filter(|_| welcome.is_none() && panels.2.is_some()).and_then(|fill| {
			let [left, top, right, bottom] = panels.bounds(width, height)?[4];
			let mut cards = Cards::new([left, top, width, height], fill, &pixels, width)?;
			cards.set_viewport(right, bottom, backdrops, card_style.is_none());
			Some(cards)
		});
		if backdrops.active() && let Some(bounds) = panels.bounds(width, height) {
			backdrops.paint(&mut pixels, width, bgra, bounds);
		}
		if let Some((rect, fill)) = welcome {
			Backdrops::paint_body(&mut pixels, width, bgra, rect, fill);
			log_line(&format!("background: welcome section {rect:?}"));
		}
		if let Some((rect, fill)) = friends_body {
			Backdrops::paint_body(&mut pixels, width, bgra, rect, fill);
			log_line(&format!("background: Friends body {rect:?}, account top {:?}", panels.1));
		}
		let spec = Texture2dDesc { width, height, mips: 1, array: 1, format, sample_count: 1, usage: 0, ..Default::default() };
		let init = SubresourceData { data: pixels.as_ptr().cast(), pitch: w * 4, slice: 0 };
		let create: unsafe extern "system" fn(*mut c_void, *const Texture2dDesc, *const SubresourceData, *mut *mut c_void) -> i32 = std::mem::transmute(slot(device, 5));
		let mut texture = std::ptr::null_mut();
		let hr = create(device, &spec, &init, &mut texture);
		if hr < 0 || texture.is_null() {
			log_line(&format!("background: CreateTexture2D {w}x{h} format {format} failed {hr:#x}"));
			return None;
		}
		log_line(&format!("background: painting {w}x{h} (format {format}, shade {}) account {:?} composer {:?}", f32::from_bits(shade), panels.1, panels.2));
		let texture = std::sync::Arc::new(WallpaperTexture(texture as usize));
		let mut scaled = Scaled { welcome, friends_body, wallpaper, device: device as usize, shade, tint, panels, backdrops, card_style, cards, width, height, format, texture: texture.clone() };
		scaled.refresh_cards(context, damage);
		// One cached image per intermediate drag size otherwise retains
		// both the GPU texture and the backing pixels indefinitely.
		if state.scaled.len() >= 4 { state.scaled.remove(0); }
		state.scaled.push(scaled);
		Some(texture)
	}
}

static TRACE_FRAMES: AtomicU32 = AtomicU32::new(0);
static TRACE_DRAWS: AtomicU32 = AtomicU32::new(0);

/// Debug: with `BD_TRACE_DRAWS` set, lists every draw of the first frames after a root upload
/// with its render target, to find which draw paints over the picture.
unsafe fn trace_draw(context: *mut c_void, args: [u32; 4]) {
	unsafe {
		if std::env::var_os("BD_TRACE_DRAWS").is_none() {
			return;
		}
		survey_targets(context, args);
		let frame = TRACE_FRAMES.load(Ordering::Relaxed);
		if frame == 0 || frame > 40 || TRACE_DRAWS.fetch_add(1, Ordering::Relaxed) >= 120 {
			return;
		}
		let get_targets: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 89));
		let mut view = std::ptr::null_mut();
		get_targets(context, 1, &mut view, std::ptr::null_mut());
		let mut size = (0, 0, 0, 0);
		if !view.is_null() {
			let get_resource: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(view, 7));
			let mut target = std::ptr::null_mut();
			get_resource(view, &mut target);
			if !target.is_null() {
				let get_desc: unsafe extern "system" fn(*mut c_void, *mut Texture2dDesc) = std::mem::transmute(slot(target, 10));
				let mut desc = Texture2dDesc::default();
				get_desc(target, &mut desc);
				size = (desc.width, desc.height, desc.format, target as usize);
				release(target);
			}
			release(view);
		}
		let (scissor, viewport) = clip_state(context);
		log_line(&format!(
			"draw f{frame} #{} scissor {scissor:?} viewport {viewport:?} args {args:?} target {}x{} fmt {} res {:#x}",
			TRACE_DRAWS.load(Ordering::Relaxed),
			size.0,
			size.1,
			size.2,
			size.3
		));
	}
}

static TARGETS: Mutex<Vec<(u32, u32, u32, usize)>> = Mutex::new(Vec::new());

/// Debug: logs each distinct render target (size, format, resource) that any draw hits, so
/// offscreen passes and extra swapchains show up with their first draw.
unsafe fn survey_targets(context: *mut c_void, args: [u32; 4]) {
	unsafe {
		let get_targets: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 89));
		let mut view = std::ptr::null_mut();
		get_targets(context, 1, &mut view, std::ptr::null_mut());
		if view.is_null() {
			log_line("target none (draw without render target)");
			return;
		}
		let get_resource: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(view, 7));
		let mut target = std::ptr::null_mut();
		get_resource(view, &mut target);
		release(view);
		if target.is_null() {
			return;
		}
		let get_desc: unsafe extern "system" fn(*mut c_void, *mut Texture2dDesc) = std::mem::transmute(slot(target, 10));
		let mut desc = Texture2dDesc::default();
		get_desc(target, &mut desc);
		let key = (desc.width, desc.height, desc.format, target as usize);
		release(target);
		let mut seen = TARGETS.lock().unwrap();
		if seen.len() < 200 && !seen.contains(&key) {
			seen.push(key);
			let (scissor, viewport) = clip_state(context);
			log_line(&format!(
				"target {}x{} fmt {} bind {:#x} usage {} res {:#x} first draw args {args:?} scissor {scissor:?} viewport {viewport:?}",
				key.0, key.1, key.2, desc.bind, desc.usage, key.3
			));
		}
	}
}

const PROBES: [(u32, u32, &str); 4] = [(700, 620, "chat-grey"), (700, 200, "chat-up"), (1300, 500, "members"), (200, 450, "side-grey")];
static PROBE_LAST: Mutex<[u32; 4]> = Mutex::new([0; 4]);
static PROBE_STAGING: Mutex<(usize, usize)> = Mutex::new((0, 0));

/// Debug: after each draw into a window-sized target, reads four pixels back and logs the ones the
/// draw changed, which names the draw that paints each region.
pub unsafe fn after_draw(context: *mut c_void, args: [u32; 4], blend_fixed: bool) {
	unsafe {
		if std::env::var_os("BD_TRACE_DRAWS").is_none() || TRACE_FRAMES.load(Ordering::Relaxed) == 0 || TRACE_FRAMES.load(Ordering::Relaxed) > 1_000_000 {
			return;
		}
		let get_targets: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 89));
		let mut view = std::ptr::null_mut();
		get_targets(context, 1, &mut view, std::ptr::null_mut());
		if view.is_null() {
			return;
		}
		let get_resource: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(view, 7));
		let mut target = std::ptr::null_mut();
		get_resource(view, &mut target);
		release(view);
		if target.is_null() {
			return;
		}
		let get_desc: unsafe extern "system" fn(*mut c_void, *mut Texture2dDesc) = std::mem::transmute(slot(target, 10));
		let mut desc = Texture2dDesc::default();
		get_desc(target, &mut desc);
		let (root_w, root_h) = *ROOT.lock().unwrap();
		if desc.width < 800 || desc.width.abs_diff(root_w) > 64 || desc.height.abs_diff(root_h) > 64 || !FORMATS_BGRA.contains(&desc.format) {
			release(target);
			return;
		}
		let get_device: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 3));
		let mut device = std::ptr::null_mut();
		get_device(context, &mut device);
		let mut staging = PROBE_STAGING.lock().unwrap();
		if staging.0 != device as usize {
			let spec = Texture2dDesc { width: 4, height: 4, mips: 1, array: 1, format: desc.format, sample_count: 1, usage: 3, cpu: 0x20000, ..Default::default() };
			let create: unsafe extern "system" fn(*mut c_void, *const Texture2dDesc, *const SubresourceData, *mut *mut c_void) -> i32 = std::mem::transmute(slot(device, 5));
			let mut texture = std::ptr::null_mut();
			if create(device, &spec, std::ptr::null(), &mut texture) < 0 || texture.is_null() {
				release(device);
				release(target);
				return;
			}
			*staging = (device as usize, texture as usize);
		}
		release(device);
		let texture = staging.1 as *mut c_void;
		let copy: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, u32, *mut c_void, u32, *const c_void) = std::mem::transmute(slot(context, 46));
		let map: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, *mut [usize; 3]) -> i32 = std::mem::transmute(slot(context, 14));
		let unmap: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) = std::mem::transmute(slot(context, 15));
		let (scissor, _) = clip_state(context);
		dump_target(context, target, &desc, scissor);
		let mut last = PROBE_LAST.lock().unwrap();
		for (i, (x, y, name)) in PROBES.iter().enumerate() {
			let region = [*x, *y, 0u32, *x + 1, *y + 1, 1u32];
			copy(context, texture, 0, 0, 0, 0, target, 0, region.as_ptr() as *const c_void);
			let mut mapped = [0usize; 3];
			if map(context, texture, 0, 1, 0, &mut mapped) >= 0 && mapped[0] != 0 {
				let value = *(mapped[0] as *const u32);
				unmap(context, texture, 0);
				if value != last[i] {
					last[i] = value;
					log_line(&format!(
						"probe f{} draw #{} {name} ({x},{y}) bgra {:#010x} args {args:?} scissor {scissor:?} blendfix {} res {:#x}",
						TRACE_FRAMES.load(Ordering::Relaxed),
						TRACE_DRAWS.load(Ordering::Relaxed),
						value,
						blend_fixed,
						target as usize
					));
				}
			}
		}
		release(target);
	}
}

static DUMP_STAGING: Mutex<(usize, usize)> = Mutex::new((0, 0));
static DUMP_STATE: Mutex<(u32, u32, u32)> = Mutex::new((0, 0, 0));

/// Debug (while logs\\dump.flag exists, under BD_TRACE_DRAWS): writes quarter-size BMPs of the window-sized target after every draw of a few
/// partial-redraw frames. Pixels with alpha below 255 are tinted magenta.
unsafe fn dump_target(context: *mut c_void, target: *mut c_void, desc: &Texture2dDesc, scissor: Option<[i32; 4]>) {
	unsafe {
		let frame = TRACE_FRAMES.load(Ordering::Relaxed);
		let partial = scissor.is_some_and(|[l, _, r, _]| r - l < desc.width as i32 - 100);
		let mut state = DUMP_STATE.lock().unwrap();
		if !partial || frame < 400 || state.2 >= 220 || (state.0 != frame && state.1 >= 8) {
			return;
		}
		if state.0 != frame {
			state.0 = frame;
			state.1 += 1;
		}
		state.2 += 1;
		let get_device: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(slot(context, 3));
		let mut device = std::ptr::null_mut();
		get_device(context, &mut device);
		let mut staging = DUMP_STAGING.lock().unwrap();
		if staging.0 != device as usize {
			let spec = Texture2dDesc { width: desc.width, height: desc.height, mips: 1, array: 1, format: desc.format, sample_count: 1, usage: 3, cpu: 0x20000, ..Default::default() };
			let create: unsafe extern "system" fn(*mut c_void, *const Texture2dDesc, *const SubresourceData, *mut *mut c_void) -> i32 = std::mem::transmute(slot(device, 5));
			let mut texture = std::ptr::null_mut();
			if create(device, &spec, std::ptr::null(), &mut texture) < 0 || texture.is_null() {
				release(device);
				return;
			}
			*staging = (device as usize, texture as usize);
		}
		release(device);
		let texture = staging.1 as *mut c_void;
		let copy_resource: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) = std::mem::transmute(slot(context, 47));
		let map: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, *mut [usize; 3]) -> i32 = std::mem::transmute(slot(context, 14));
		let unmap: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) = std::mem::transmute(slot(context, 15));
		copy_resource(context, texture, target);
		let mut mapped = [0usize; 3];
		if map(context, texture, 0, 1, 0, &mut mapped) < 0 || mapped[0] == 0 {
			return;
		}
		let (w, h) = (desc.width as usize / 4, desc.height as usize / 4);
		let mut bmp = Vec::with_capacity(54 + w * h * 3);
		let size = (54 + w * h * 3) as u32;
		bmp.extend_from_slice(b"BM");
		bmp.extend_from_slice(&size.to_le_bytes());
		bmp.extend_from_slice(&[0; 4]);
		bmp.extend_from_slice(&54u32.to_le_bytes());
		bmp.extend_from_slice(&40u32.to_le_bytes());
		bmp.extend_from_slice(&(w as i32).to_le_bytes());
		bmp.extend_from_slice(&(h as i32).to_le_bytes()); // bottom-up
		bmp.extend_from_slice(&1u16.to_le_bytes());
		bmp.extend_from_slice(&24u16.to_le_bytes());
		bmp.extend_from_slice(&[0; 24]);
		for row in (0..h).rev() {
			let line = (mapped[0] + row * 4 * mapped[1]) as *const u8;
			for col in 0..w {
				let px = line.add(col * 16);
				let (mut b, mut g, mut r, a) = (*px as u32, *px.add(1) as u32, *px.add(2) as u32, *px.add(3) as u32);
				if a < 255 {
					r = (r + 255) / 2;
					g /= 2;
					b = (b + 255) / 2;
				}
				bmp.extend_from_slice(&[b as u8, g as u8, r as u8]);
			}
		}
		unmap(context, texture, 0);
		if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
			let dir = PathBuf::from(dir).join("BetterDiscord Phoenix").join("logs").join("dump");
			let _ = std::fs::create_dir_all(&dir);
			let name = format!("f{frame:04}_n{:03}_{:x}_s{}.bmp", state.2, target as usize & 0xffff, scissor.map(|s| format!("{}-{}-{}-{}", s[0], s[1], s[2], s[3])).unwrap_or_default());
			let _ = std::fs::write(dir.join(name), bmp);
		}
	}
}
