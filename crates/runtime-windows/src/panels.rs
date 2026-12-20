use crate::damage::Rect;
use crate::style::node_style;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Fill {
	color: [u8; 3],
	alpha: f32,
	corners: [f32; 4],
	margins: [u32; 4],
	padding: [u32; 4],
}

impl Fill {
	pub fn top_padding(self) -> u32 { self.padding[0] }

	pub fn from_theme(id: &'static str) -> Option<Self> {
		let style = node_style(id, 0)?;
		Some(Self { color: style.rgb, alpha: style.hsla[3], corners: style.corners, margins: style.margins, padding: style.padding })
	}
}

fn inset([left, top, right, bottom]: Rect, [north, east, south, west]: Rect) -> Rect {
	[left.saturating_add(west), top.saturating_add(north), right.saturating_sub(east), bottom.saturating_sub(south)]
}

#[derive(Clone, Copy)]
pub struct ListClips {
	lists: [Option<(Rect, Rect)>; 4],
	title: Option<(Rect, Rect)>,
	glyph_bottom: Option<f32>,
}

impl ListClips {
	pub fn apply_batch(mut self, words: &mut [u32], stride: usize) {
		if matches!(stride, 28 | 30) && let Some(([start, upper, end, lower], _)) = self.lists[3] {
			for glyph in words.chunks_exact(stride) {
				let [left, top, width, height] = [14, 15, 16, 17].map(|index| f32::from_bits(glyph[index]));
				if (left - start as f32).abs() <= 1.0 && width > (end - start) as f32 * 0.5
					&& width <= (end - start) as f32 + 1.0 && height >= (lower - upper) as f32 {
					if top != upper as f32 || self.glyph_bottom.is_some_and(|bottom| bottom != top + height) {
						self.glyph_bottom = None;
						break;
					}
					self.glyph_bottom = Some(top + height);
				}
			}
		}
		for element in words.chunks_exact_mut(stride) { self.apply(element); }
	}

	pub fn apply(&self, words: &mut [u32]) {
		let (bounds, mask) = match (words.len(), words[0]) {
			(40, _) => (2, 6),
			(24, _) => (12, 16),
			(28, 2) if words[3] == 0 || f32::from_bits(words[3]).abs() >= 1.0 => (2, 10),
			(28, _) => (10, 14),
			// Phoenix also submits extended monochrome sprites. The atlas,
			// bounds, mask and transform prefix match the 28-word layout.
			// The first word is draw order, not a sprite type.
			(30, _) => (10, 14),
			_ => return,
		};
		let read = |offset| f32::from_bits(words[offset]);
		let [left, top, width, height] = [mask, mask + 1, mask + 2, mask + 3].map(read);
		if !(width > 0.0 && height > 0.0 && read(bounds + 2) > 0.0 && read(bounds + 3) > 0.0) { return; }
		let [image_left, image_top, image_width, image_height] = [bounds, bounds + 1, bounds + 2, bounds + 3].map(read);
		if let Some(([_, _, width_limit, height_limit], content)) = self.title
			&& image_top >= 0.0 && image_top + image_height <= height_limit as f32
			&& image_left >= 0.0 && image_left + image_width <= width_limit as f32
			&& image_width <= height_limit as f32 && matches!(bounds, 10 | 12)
		{
			let [west, north, east, south] = content.map(|value| value as f32);
			if image_width <= east - west && image_height <= south - north {
				let aligned = image_left.clamp(west, east - image_width);
				let vertical = image_top.clamp(north, south - image_height);
				if aligned >= left && aligned + image_width <= left + width && vertical >= top && vertical + image_height <= top + height {
					words[bounds] = aligned.to_bits();
					words[bounds + 1] = vertical.to_bits();
				}
			}
			return;
		}
		for (index, entry) in self.lists.iter().enumerate() {
			let Some((outer, inner)) = *entry else { continue };
			let [start, upper, end, lower] = outer.map(|value| value as f32);
			// Partial draws can split the app mask anywhere across a row.
			// Intersect the actual visible fragment, even when its mask starts
			// outside the column or ends short of the panel's right edge.
			if index == 2 && left < end && left + width > start
				&& top >= 0. && top < lower && top + height > inner[3] as f32
				&& image_left >= inner[0] as f32 - 1. && image_left + image_width <= end + 1.
				&& image_top >= upper && image_top < lower && image_top + image_height > inner[3] as f32
				&& image_height < end - start
			{
				words[mask + 3] = (inner[3] as f32 - top).max(0.).to_bits();
				#[cfg(not(test))]
				{
					static SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
					let bit = 1 << (words.len() % 32);
					if SEEN.fetch_or(bit, std::sync::atomic::Ordering::Relaxed) & bit == 0 {
						crate::d3d::log_line(&format!("members: stride={} fragment bottom={} clipped to {}", words.len() * 4, top + height, inner[3]));
					}
				}
				return;
			}
			// Rounded message fills arrive as several small masks, including
			// antialiased edge strips. Clip each piece without moving the row.
			if index == 3 && words.len() == 40 && words[10] == 0
				&& (image_left - inner[0] as f32).abs() <= 1.0
				&& image_width > (end - start) * 0.5 && image_left + image_width < inner[2] as f32 - 1.0
				&& image_top < lower && left >= image_left - 1.0 && left + width <= image_left + image_width + 1.0
				&& top >= image_top - 1.0 && top + height <= image_top + image_height + 1.0
			{
				words[mask + 3] = height.min((inner[3] as f32 - top).max(0.)).to_bits();
				return;
			}
			if index == 3 && bounds == 10 && left > inner[0] as f32 + 1.0 && left + width <= end && width > (end - start) * 0.5
				&& top >= upper && top < lower && self.glyph_bottom == Some(top + height) {
				words[mask + 3] = (inner[3] as f32 - top).max(0.0).to_bits();
				return;
			}
			// A DM row can have independent avatar, badge and text masks.
			// Intersect only the bottom edge of nested row masks. Their
			// horizontal clip and local origin belong to the native element.
			if matches!(index, 1 | 2) && image_left >= start && image_left + image_width <= end
				&& left >= start - 1.0 && left + width <= end + 1.0
				&& top >= upper && top < lower
				&& top + height > inner[3] as f32 && width < (end - start) * 0.5
			{
				let clipped = (inner[3] as f32 - top).max(0.0);
				words[mask + 3] = clipped.to_bits();
				#[cfg(not(test))]
				if index == 1 && words.len() == 30 {
					static FIRST: std::sync::Once = std::sync::Once::new();
					FIRST.call_once(|| crate::d3d::log_line(&format!("DM glyph clip: top={top} height={height} clipped={clipped}")));
				}
				return;
			}
			let spans_header_and_footer = top < upper - 1.0 && top + height >= lower && left + width >= end - 1.0;
			// A square native message fill can use the inset row viewport
			// instead of the full chat column mask.
			let aligned = (left - start).abs() <= 1.0
				|| (index == 3 && (left - inner[0] as f32).abs() <= 1.0 && left + width <= end + 1.);
			let viewport = matches!(index, 2 | 3) && !spans_header_and_footer && aligned
				&& width > (end - start) * 0.5 && width <= end - start + 1.0 && height >= lower - upper;
			let compact = width < (end - start) * 0.5 && height < lower - upper;
			let inside_column = (image_left >= start - 1.0 || index == 0) && image_left + image_width <= end + 1.0;
			let member_row = index == 2 && left >= start - 1. && left + width <= end + 1.
				&& top >= upper - 1. && top < lower && image_left >= start - 1. && image_left < end;
			let scoped = index != 3 && inside_column && left >= start - 1.0 && left + width <= end + 1.0
				&& top >= upper - 1.0 && top < lower && (index == 0 || !compact || bounds == 10);
			// The composer backing begins at the top of its padding. The field
			// itself begins at the bottom of the themed message gutter.
			// A gradient can also end at the field after the composer is inset.
			let inset_fade = index == 3 && image_left >= start - 1.0 && image_left <= inner[0] as f32 + 1.0
				&& image_left + image_width <= end + 1.0
				&& ((image_top + image_height - lower).abs() <= 1.0
					|| (image_top - inner[3] as f32).abs() <= 1.0);
			let at_footer = (image_top - lower).abs() <= 1.0
				|| (index == 3 && (image_top - inner[3] as f32).abs() <= 1.0);
			if words.len() == 40 && words[10] == 1
				&& (inset_fade || (at_footer && (image_left - start).abs() <= 1.0))
				&& image_width > (end - start) * 0.5 && image_height < image_width
				&& (index == 0 || index == 3) {
				words[5] = 0;
				return;
			}
			let scroll_layer = index == 3 && words.len() == 40 && words[10] != 0 && (image_left - start).abs() <= 1.0
				&& image_width > (end - start) * 0.5 && image_left + image_width <= end + 1.0
				&& image_top >= upper && image_top <= lower && width > end - start;
			if !scoped && !scroll_layer && !viewport && !member_row { continue; }
			let [west, mut north, east, mut south] = inner.map(|value| value as f32);
			if viewport {
				north += top - upper;
				south += top - upper;
			}
			let mut origin = left;
			if index == 0 && image_width < end - start && image_height < end - start && (left < west || left + width > east) {
				let shift = ((west + east - start - end) * 0.5).round();
				let offset = if image_left <= start && image_left + image_width <= west { west - start } else { shift };
				words[bounds] = (image_left + offset).to_bits();
				if width < end - start - 1.0 { origin += offset; }
				if words.len() == 24 && (image_top - upper).abs() <= 1.0 && image_width == image_height && image_top < north {
					let size = (image_top + image_height - north).min(east - west);
					if size > 0.0 {
						let fitted = [(west + east - size) * 0.5, north, size, size];
						words[bounds..bounds + 4].copy_from_slice(&fitted.map(f32::to_bits));
					}
				}
			}
			let clipped_left = origin.max(west);
			let clipped_top = top.max(north);
			let clipped = [clipped_left, clipped_top, (origin + width).min(east) - clipped_left, (top + height).min(south) - clipped_top];
			words[mask..mask + 4].copy_from_slice(&[clipped[0], clipped[1], clipped[2].max(0.0), clipped[3].max(0.0)].map(f32::to_bits));
			return;
		}
	}
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Backdrops([Option<Fill>; 6]);

#[derive(Clone, Copy)]
pub struct Sprite {
	bounds: Rect,
	clip: Rect,
	local_top: i32,
}

impl Sprite {
	pub fn read(words: &[u32]) -> Option<Self> {
		if words.len() != 24 || words[0] == 0 { return None; }
		let values = [12, 13, 14, 15, 16, 17, 18, 19].map(|index| f32::from_bits(words[index]));
		if !values.iter().all(|value| value.is_finite()) { return None; }
		let [left, top, width, height, start, upper, span, depth] = values.map(|value| value.round() as u32);
		(width == height && width > 0 && span > width && depth > height).then_some(Self {
			bounds: [left, top, width, height], clip: [start, upper, span, depth],
			local_top: (values[1] - values[5]).round() as i32,
		})
	}
}

pub struct Cards {
	pub area: Rect,
	viewport: Rect,
	members: Option<Fill>,
	continuous: bool,
	fill: Fill,
	base: Vec<u8>,
	previous: Option<Vec<Rect>>,
	anchors: Vec<i32>,
	pending: Vec<u32>,
	pub refresh: Option<bool>,
}

impl Cards {
	pub fn new(area: Rect, fill: Fill, pixels: &[u8], width: u32) -> Option<Self> {
		let [left, top, right, bottom] = area;
		if left >= right || top >= bottom || right > width || bottom as usize > pixels.len() / 4 / width as usize { return None; }
		let mut base = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
		for row in top..bottom {
			base.extend_from_slice(&pixels[((row * width + left) * 4) as usize..((row * width + right) * 4) as usize]);
		}
		Some(Self { area, viewport: area, members: None, continuous: false, fill, base, previous: None, anchors: Vec::new(), pending: Vec::new(), refresh: None })
	}

	pub fn set_viewport(&mut self, right: u32, bottom: u32, backdrops: Backdrops, continuous: bool) {
		self.continuous = continuous;
		self.viewport[2] = right.min(self.area[2]);
		self.viewport[3] = bottom.min(self.area[3]);
		self.members = backdrops.0[5];
	}

	pub fn follow_composer(&mut self, composer: Option<[u32; 2]>, damage: Rect) {
		let Some([origin, width]) = composer else { return };
		let [left, top, right, bottom] = self.area;
		if origin <= left || damage[0] > left || damage[1] > top || damage[2] < right || damage[3] < bottom { return; }
		let edge = origin.saturating_add(width).saturating_add(origin - left);
		if edge <= right && edge != self.viewport[2] {
			self.viewport[2] = edge;
			self.previous = None;
			self.anchors.clear();
			self.pending.clear();
		}
	}

	fn groups(&mut self, images: &[Sprite], rects: &[Rect], damage: Rect) -> Option<Vec<Rect>> {
		let [left, top, right, bottom] = self.viewport;
		if left >= right || top >= bottom { return None; }
		if self.continuous {
			return self.previous.is_none().then(|| vec![[0, 0, right - left, bottom - top]]);
		}
		if damage[1] >= bottom || damage[3] <= top || damage[2] <= left || damage[0] >= right { return None; }
		let partial = damage[1] > top || damage[3] < bottom;
		let mut translated = false;
		let images: Vec<_> = images.iter().copied().filter_map(|mut image| {
			let [start, upper, span, depth] = image.clip;
			let [column, _, size, _] = image.bounds;
			if start.abs_diff(left) > 1 || span > right - left || span <= (right - left) / 2 || depth < bottom - top
				|| column < left || column >= right || size > right - column { return None; }
			let screen = i64::from(top) + i64::from(image.local_top);
			if screen >= i64::from(bottom) || screen + i64::from(size) <= i64::from(top) { return None; }
			translated |= upper != top;
			image.bounds[1] = screen.max(0) as u32;
			Some(image)
		}).collect();
		let mut anchors: Vec<_> = images.iter().filter(|image| {
			let [column, _, size, _] = image.bounds;
			column > left && column - left < size && size < image.clip[2] / 2
		}).map(|image| image.local_top).collect();
		anchors.sort_unstable();
		anchors.dedup();
		let moved = anchors != self.anchors;
		self.anchors = anchors;
		if !partial && damage[0] <= left && damage[2] >= right {
			self.refresh = Some(false);
		} else if moved && self.previous.is_some() {
			self.refresh = Some(true);
		}
		let scrolling = moved && translated && self.previous.is_some() && !self.anchors.is_empty();
		if moved { self.pending.clear(); }
		let resuming = !self.pending.is_empty() && translated && partial;
		if !scrolling && !resuming && damage[0] > left { return None; }
		let known: Vec<_> = rects.iter().filter(|&&[start, upper, end, lower]| {
			!translated && start.abs_diff(left) <= 1 && end <= right && end > left + (right - left) / 2 && upper < bottom && lower > top
		}).collect();
		let edge = images.iter().map(|image| image.clip[0].saturating_add(image.clip[2]))
			.chain(known.iter().map(|rect| rect[2])).max().unwrap_or(right).min(right);
		let previous_width = self.previous.as_ref().and_then(|rows| rows.first()).map(|row| row[2]);
		if !scrolling && !resuming && (partial || damage[2] < edge || previous_width.is_some_and(|width| width > damage[2] - left)) { return None; }
		let mut starts: Vec<_> = known.iter().map(|rect| rect[1].saturating_sub(top)).collect();
		for image in &images {
			let [column, row, size, _] = image.bounds;
			let inset = column.saturating_sub(left);
			if column <= left || inset >= size || row >= bottom || size >= image.clip[2] / 2 { continue; }
			if known.iter().any(|rect| (rect[1]..rect[3]).contains(&row)) { continue; }
			if images.iter().any(|other| {
				let [other_left, other_top, side, _] = other.bounds;
				side < size && other_left > column && other_left - column < side && other_top.abs_diff(row) < side / 2
			}) { continue; }
			let reply = images.iter().find(|other| {
				let [other_left, other_top, side, _] = other.bounds;
				side < size && other_left.abs_diff((column + size).saturating_add(inset)) <= 1 && other_top < row && row - other_top < size
			});
			let start = reply.map_or(row, |other| other.bounds[1]).saturating_sub(self.fill.padding[0]);
			starts.push(start.clamp(top, bottom) - top);
		}
		if starts.is_empty() {
			if partial || damage[2] < right { return None; }
			return Some(vec![[0, 0, previous_width?, bottom - top]]);
		}
		starts.sort_unstable();
		starts.dedup();
		if scrolling || resuming {
			let [north, east, south, west] = self.fill.margins;
			let [nw, ne, se, sw] = self.fill.corners;
			let above = south.saturating_add(sw.max(se).ceil() as u32);
			let below = north.saturating_add(nw.max(ne).ceil() as u32);
			if scrolling { self.pending.clone_from(&starts); }
			let count = self.pending.len();
			self.pending.retain(|start| {
				let boundary = top + start;
				damage[0] > left.saturating_add(west) || damage[2] < edge.saturating_sub(east)
					|| damage[1] > boundary.saturating_sub(above).max(top)
					|| damage[3] < boundary.saturating_add(below).min(bottom)
			});
			if resuming && self.pending.len() == count { return None; }
			starts.retain(|start| self.pending.binary_search(start).is_err());
		} else {
			self.pending.clear();
		}
		let mut rows = Vec::new();
		let height = bottom - top;
		if starts.first().is_none_or(|first| *first > self.fill.margins[2]) { starts.insert(0, 0); }
		for (index, start) in starts.iter().copied().enumerate() {
			let end = starts.get(index + 1).copied().unwrap_or(height);
			rows.push([0, start, edge - left, end]);
		}
		Some(rows)
	}

	pub fn render(&mut self, images: &[Sprite], rects: &[Rect], damage: Rect, bgra: bool) -> Option<Vec<u8>> {
		let rows = self.groups(images, rects, damage)?;
		if self.previous.as_ref() == Some(&rows) { return None; }
		crate::hover::event(|| format!("message groups {rows:?}"));
		let mut pixels = self.base.clone();
		let mut layers = Backdrops::default();
		layers.0[0] = Some(self.fill);
		let mut bounds = [[0; 4]; 6];
		for row in &rows {
			bounds[0] = *row;
			layers.paint(&mut pixels, self.area[2] - self.area[0], bgra, bounds);
		}
		if self.viewport[2] < self.area[2] {
			layers.0[0] = self.members;
			bounds[0] = [self.viewport[2] - self.area[0], 0, self.area[2] - self.area[0], self.area[3] - self.area[1]];
			layers.paint(&mut pixels, self.area[2] - self.area[0], bgra, bounds);
		}
		self.previous = Some(rows);
		Some(pixels)
	}
}

impl Backdrops {
	pub fn chat(&self) -> Option<Fill> {
		self.0[4]
	}

	pub fn from_theme() -> Self {
		Self(["titlebar", "server-rail", "sidebar-panel", "channel-header", "chat-panel", "members-panel"].map(Fill::from_theme))
	}

	pub fn active(&self) -> bool {
		self.0.iter().any(Option::is_some)
	}

	// Friends has native GPUI surfaces for the header, list and activity.
	// Keep only the shared title and navigation backgrounds on that page.
	pub fn for_view(mut self, friends: bool) -> Self {
		if friends { self.0[3..].fill(None); }
		self
	}

	pub fn list_clips(&self, bounds: [Rect; 6]) -> ListClips {
		let content_box = |index: usize| {
			let fill = self.0[index]?;
			let outer = bounds[index];
			let content = inset(inset(outer, fill.margins), fill.padding);
			(content[0] < content[2] && content[1] < content[3]).then_some((outer, content))
		};
		ListClips {
			glyph_bottom: None,
			lists: [1, 2, 5, 4].map(content_box),
			title: content_box(0).filter(|_| self.0[0].is_some_and(|fill| fill.padding != [0; 4])),
		}
	}

	pub fn paint_body(pixels: &mut [u8], width: u32, bgra: bool, rect: Rect, fill: Fill) {
		let mut layers = Self::default();
		layers.0[0] = Some(fill);
		let mut bounds = [[0; 4]; 6];
		bounds[0] = rect;
		layers.paint(pixels, width, bgra, bounds);
	}

	pub fn paint(&self, pixels: &mut [u8], width: u32, bgra: bool, bounds: [Rect; 6]) {
		for (fill, rect) in self.0.iter().zip(bounds) {
			let Some(fill) = fill else { continue };
			let [left, top, right, bottom] = inset(rect, fill.margins);
			let start = [left, top];
			let end = [right.min(width), bottom.min(pixels.len() as u32 / 4 / width)];
			if start[0] >= end[0] || start[1] >= end[1] { continue; }
			let corners = fill.corners.map(|radius| radius.clamp(0.0, (end[0] - start[0]).min(end[1] - start[1]) as f32 * 0.5));
			let mut color = fill.color;
			if bgra { color.reverse(); }
			let blend: [[u8; 256]; 3] = color.map(|tint| std::array::from_fn(|value| {
				(value as f32 * (1.0 - fill.alpha) + tint as f32 * fill.alpha).round() as u8
			}));
			for row in start[1]..end[1] {
				let north = row - start[1];
				let south = end[1] - row - 1;
				let radii = if north < south { [corners[0], corners[1]] } else { [corners[3], corners[2]] };
				let depth = north.min(south) as f32 + 0.5;
				for column in start[0]..end[0] {
					let radius = radii[usize::from(column - start[0] >= end[0] - column)];
					let vertical = radius - depth;
					let index = ((row * width + column) * 4) as usize;
					let horizontal = (radius - (column - start[0]).min(end[0] - column - 1) as f32 - 0.5).max(0.0);
					if horizontal <= 0.0 || vertical <= 0.0 {
						for (channel, table) in pixels[index..index + 3].iter_mut().zip(&blend) {
							*channel = table[*channel as usize];
						}
						continue;
					}
					let coverage = (radius + 0.5 - (horizontal * horizontal + vertical * vertical).sqrt()).clamp(0.0, 1.0);
					let alpha = coverage * fill.alpha;
					for (channel, tint) in pixels[index..index + 3].iter_mut().zip(color) {
						*channel = (*channel as f32 * (1.0 - alpha) + tint as f32 * alpha).round() as u8;
					}
				}
			}
		}
	}
}

#[test]
fn cards_change_on_scroll_not_on_partial_hover_uploads() {
	let fill = Fill { color: [0; 3], alpha: 0.5, corners: [0.0; 4], margins: [0, 5, 10, 5], padding: [4, 0, 0, 0] };
	let mut cards = Cards::new([371, 82, 1121, 807], fill, &vec![200; 1121 * 807 * 4], 1121).unwrap();
	let sprite = |bounds: Rect| Sprite { bounds, clip: [371, 82, 734, 741], local_top: bounds[1] as i32 - 82 };
	let images = [sprite([387, 85, 40, 40]), sprite([383, 316, 48, 48]), sprite([387, 320, 40, 40]), sprite([443, 384, 16, 16]), sprite([387, 407, 40, 40])];
	let mentions = [[371, 59, 1105, 299], [371, 381, 1105, 783]];
	let scroll = [368, 79, 1108, 826];
	let first = cards.render(&images, &mentions, scroll, true).unwrap();
	assert_eq!(cards.previous.as_deref().unwrap(), [[0, 0, 734, 234], [0, 234, 734, 299], [0, 299, 734, 725]]);
	let pixel = |row: usize| (row * 750 + 20) * 4;
	assert_eq!(first[pixel(230)], 200);
	assert_eq!(first[pixel(240)], 100);
	assert_eq!(first[pixel(240) + 720 * 4], 200);
	for damage in [[380, 626, 958, 680], [368, 378, 1108, 786], [1178, 305, 1231, 330], [368, 79, 650, 826]] {
		assert!(cards.render(&images[..1], &[], damage, true).is_none());
	}
	assert!(cards.render(&[], &[], scroll, true).is_none());
	assert!(cards.render(&images, &mentions, scroll, true).is_none());
	let moved = cards.render(&images[3..], &[[371, 0, 1105, 138]], scroll, true).unwrap();
	assert_eq!(cards.previous.as_deref().unwrap(), [[0, 0, 734, 298], [0, 298, 734, 725]]);
	assert_eq!(moved[pixel(230)], 100);
	assert_eq!(moved[pixel(240)], 100);
	assert_eq!(moved[pixel(295)], 200);
	let reset = cards.render(&[], &[], [0, 0, 1386, 873], true).unwrap();
	assert_eq!(reset[pixel(295)], 100);
	assert_eq!(cards.previous.as_deref().unwrap(), [[0, 0, 734, 725]]);
}

#[test]
fn signed_scroll_masks_and_split_damage_follow_the_viewport() {
	let fill = Fill { color: [0; 3], alpha: 0.5, corners: [0.0; 4], margins: [0, 5, 10, 5], padding: [4, 0, 0, 0] };
	let mut cards = Cards::new([371, 82, 1386, 873], fill, &vec![200; 1386 * 873 * 4], 1386).unwrap();
	cards.set_viewport(1121, 807, Backdrops::default(), false);
	let sprite = |row: f32, origin: f32| {
		let mut words = [0; 24];
		words[0] = 1;
		words[12..20].copy_from_slice(&[387.0, row, 40.0, 40.0, 371.0, origin, 734.0, 741.0].map(f32::to_bits));
		Sprite::read(&words).unwrap()
	};
	let images = [sprite(74.0, 0.0), sprite(82.0, -82.0), sprite(320.0, -233.0)];
	let stale = [[371, 59, 1105, 299], [371, 396, 1105, 798]];
	let full = [0, 0, 1386, 873];
	let rows = cards.groups(&images, &stale, full).unwrap();
	assert_eq!(rows, [[0, 0, 734, 70], [0, 70, 734, 160], [0, 160, 734, 549], [0, 549, 734, 725]]);
	cards.previous = Some(rows);
	let moved = [sprite(74.0, 11.0), sprite(82.0, -71.0), sprite(320.0, -222.0)];
	let split = cards.groups(&moved, &stale, [368, 379, 1118, 797]).unwrap();
	assert_eq!(split, [[0, 0, 734, 538], [0, 538, 734, 725]]);
	cards.previous = Some(split);
	let combined = cards.groups(&moved, &stale, [368, 79, 1118, 300]).unwrap();
	assert_eq!(combined, [[0, 0, 734, 59], [0, 59, 734, 149], [0, 149, 734, 538], [0, 538, 734, 725]]);
	cards.follow_composer(Some([379, 917]), full);
	assert_eq!(cards.viewport[2], 1304);
	assert!(cards.previous.is_none());
}

#[test]
fn nested_message_text_stops_at_the_composer_gutter() {
	let mut theme = Backdrops::default();
	theme.0[4] = Some(Fill { color: [0; 3], alpha: 0.8, corners: [0.0; 4], margins: [0, 5, 10, 5], padding: [0; 4] });
	let mut bounds = [[0; 4]; 6];
	bounds[4] = [370, 82, 1121, 807];
	let clips = theme.list_clips(bounds);
	for origin in [82.0f32, 84.0, -82.0] {
		let mut batch = [0; 56];
		batch[10..18].copy_from_slice(&[460.0, 800.0, 8.0, 14.0, 438.0, 507.0, 647.0, 316.0].map(f32::to_bits));
		batch[42..46].copy_from_slice(&[370.0, origin, 735.0, 741.0].map(f32::to_bits));
		clips.apply_batch(&mut batch, 28);
		assert_eq!(f32::from_bits(batch[17]), if origin == 82.0 { 290.0 } else { 316.0 });
	}
}

#[test]
fn full_frames_move_all_gaps_with_native_anchors_without_repair() {
	let fill = Fill { color: [0; 3], alpha: 0.5, corners: [5.0; 4], margins: [0, 5, 5, 5], padding: [10, 0, 0, 0] };
	let full = [0, 0, 400, 400];
	let mut cards = Cards::new([50, 30, 400, 400], fill, &vec![200; 400 * 400 * 4], 400).unwrap();
	cards.set_viewport(350, 370, Backdrops::default(), false);
	for offset in [0, 8, 24, 45, 28, 12, 0] {
		let images = [90, 190, 290].map(|row| {
			let mut words = [0; 24];
			words[0] = 1;
			words[12..20].copy_from_slice(&[66.0, row as f32, 40.0, 40.0, 50.0, 30.0 - offset as f32, 290.0, 350.0].map(f32::to_bits));
			Sprite::read(&words).unwrap()
		});
		let pixels = cards.render(&images, &[], full, true).unwrap();
		for row in 5..335 {
			let gap = [50, 150, 250].iter().any(|start| (start + offset - 5..start + offset).contains(&row));
			for column in [12, 145, 276] {
				assert_eq!(pixels[(row * 350 + column) * 4], if gap { 200 } else { 100 });
			}
		}
		assert_eq!(cards.refresh.take(), Some(false));
		assert!(cards.pending.is_empty());
	}
}

#[test]
fn narrow_scroll_damage_requests_one_repair_until_full_paint() {
	let fill = Fill { color: [0; 3], alpha: 0.5, corners: [5.0; 4], margins: [0, 5, 5, 5], padding: [10, 0, 0, 0] };
	let full = [0, 0, 750, 725];
	let mut cards = Cards::new(full, fill, &vec![200; 750 * 725 * 4], 750).unwrap();
	let avatar = |local_top: i32| Sprite { bounds: [16, local_top as u32 + 20, 40, 40], clip: [0, 20, 735, 741], local_top };
	let narrow = [8, 315, 586, 369];
	cards.render(&[avatar(302)], &[], full, true).unwrap();
	assert_eq!(cards.refresh.take(), Some(false));
	let pixels = cards.render(&[avatar(322), avatar(0)], &[], narrow, true).unwrap();
	assert_eq!(pixels[(291 * 750 + 20) * 4], 100);
	assert_eq!(pixels[(311 * 750 + 20) * 4], 100);
	assert_eq!(cards.refresh.take(), Some(true));
	let button = Sprite { bounds: [515, 0, 20, 20], ..avatar(300) };
	cards.render(&[avatar(0), button, avatar(322)], &[], narrow, true);
	assert_eq!(cards.refresh.take(), None);
	let repaired = cards.render(&[avatar(0), avatar(322)], &[], full, true).unwrap();
	assert_eq!(repaired[(311 * 750 + 20) * 4], 200);
	assert_eq!(cards.refresh.take(), Some(false));
	cards.render(&[avatar(302)], &[], narrow, true);
	assert_eq!(cards.refresh.take(), Some(true));
}

#[test]
fn continuous_chat_tracks_composer_but_ignores_split_scroll_damage() {
	let fill = Fill { color: [0; 3], alpha: 0.5, corners: [0.0; 4], margins: [0; 4], padding: [0; 4] };
	let mut cards = Cards::new([10, 5, 100, 80], fill, &vec![200; 100 * 80 * 4], 100).unwrap();
	cards.set_viewport(70, 65, Backdrops::default(), true);
	let full = [0, 0, 100, 80];
	let first = cards.render(&[], &[], full, true).unwrap();
	assert_eq!(first[65 * 4], 200);
	assert!(cards.render(&[], &[[10, 15, 70, 30]], [10, 5, 70, 30], true).is_none());
	cards.follow_composer(Some([12, 76]), full);
	let moved = cards.render(&[], &[], full, true).unwrap();
	assert_eq!(moved[65 * 4], 100);
	assert_eq!(moved[80 * 4], 200);
}

#[test]
fn padded_title_icons_and_chat_fades_respect_control_boundaries() {
	let mut theme = Backdrops::default();
	let fill = Fill { color: [0; 3], alpha: 0.5, corners: [0.0; 4], margins: [0, 5, 0, 5], padding: [4, 10, 4, 10] };
	theme.0[0] = Some(fill);
	theme.0[4] = Some(Fill { margins: [0, 5, 10, 5], padding: [0; 4], ..fill });
	let mut bounds = [[0; 4]; 6];
	bounds[0] = [0, 0, 1386, 33];
	bounds[4] = [371, 82, 1121, 807];
	let clips = theme.list_clips(bounds);
	let mut glyph = [0; 28];
	glyph[10..18].copy_from_slice(&[1364.0f32, 2.0, 14.0, 14.0, 0.0, 0.0, 1386.0, 33.0].map(f32::to_bits));
	clips.apply(&mut glyph);
	assert_eq!(glyph[10..12], [1357.0f32, 4.0].map(f32::to_bits));
	let mut quad = [0; 40];
	quad[10] = 1;
	quad[2..10].copy_from_slice(&[371.0f32, 807.0, 734.0, 16.0, 0.0, 0.0, 1386.0, 873.0].map(f32::to_bits));
	clips.apply(&mut quad);
	assert_eq!(quad[5], 0);
	quad[2..10].copy_from_slice(&[435.0f32, 430.0, 300.0, 432.0, 435.0, 430.0, 300.0, 432.0].map(f32::to_bits));
	let popup = quad;
	clips.apply(&mut quad);
	assert_eq!(quad, popup);
	glyph[10..18].copy_from_slice(&[400.0f32, 830.0, 10.0, 14.0, 371.0, 140.0, 735.0, 725.0].map(f32::to_bits));
	clips.apply(&mut glyph);
	assert_eq!(glyph[14..18], [376.0f32, 140.0, 730.0, 715.0].map(f32::to_bits));
	let adjusted = glyph;
	clips.apply(&mut glyph);
	assert_eq!(glyph, adjusted);
}

#[test]
fn split_tooltips_and_full_width_composer_keep_native_masks() {
	let mut theme = Backdrops::default();
	let fill = Fill { color: [0; 3], alpha: 0.8, corners: [0.0; 4], margins: [5, 5, 10, 5], padding: [0; 4] };
	theme.0[1..=4].fill(Some(fill));
	let mut bounds = [[0; 4]; 6];
	bounds[1] = [0, 33, 74, 807];
	bounds[2] = [74, 33, 371, 807];
	bounds[4] = [371, 82, 1386, 807];
	let clips = theme.list_clips(bounds);
	for geometry in [
		[69.0f32, 180.0, 172.0, 68.0, 69.0, 180.0, 5.0, 68.0],
		[69.0, 180.0, 172.0, 68.0, 74.0, 180.0, 167.0, 68.0],
		[435.0, 430.0, 300.0, 432.0, 371.0, 33.0, 1015.0, 840.0],
	] {
		let mut quad = [0; 40];
		quad[2..10].copy_from_slice(&geometry.map(f32::to_bits));
		let original = quad;
		clips.apply(&mut quad);
		assert_eq!(quad, original);
	}
	let mut glyph = [0; 28];
	glyph[10..18].copy_from_slice(&[1320.0f32, 826.0, 20.0, 20.0, 371.0, 33.0, 1015.0, 840.0].map(f32::to_bits));
	let original = glyph;
	clips.apply(&mut glyph);
	assert_eq!(glyph, original);
	glyph[10..18].copy_from_slice(&[134.0f32, 798.0, 8.0, 12.0, 134.0, 794.0, 120.0, 30.0].map(f32::to_bits));
	clips.apply(&mut glyph);
	assert_eq!(f32::from_bits(glyph[17]), 3.0);
}

#[test]
fn list_masks_center_the_rail_without_clipping_popups() {
	let mut theme = Backdrops::default();
	theme.0[1] = Some(Fill { color: [0; 3], alpha: 0.8, corners: [5.0; 4], margins: [5, 5, 10, 10], padding: [1, 2, 3, 4] });
	let mut bounds = [[0; 4]; 6];
	bounds[1] = [0, 33, 73, 807];
	let clips = theme.list_clips(bounds);
	for (size, kind, position, mask) in [(24, 1, 12, 16), (24, 2, 12, 16), (28, 1, 10, 14), (28, 2, 2, 10), (40, 1, 2, 6)] {
		let mut words = vec![0; size];
		words[0] = kind;
		let icon = [16.0f32, 777.0, 40.0, 40.0].map(f32::to_bits);
		words[position..position + 4].copy_from_slice(&icon);
		for (original, expected) in [
			([0.0, 32.0, 72.0, 791.0], [14.0, 39.0, 52.0, 755.0]),
			([16.0, 777.0, 40.0, 40.0], [16.0, 777.0, 40.0, 17.0]),
			([0.0, 32.0, 1386.0, 791.0], [0.0, 32.0, 1386.0, 791.0]),
			([8.0, 807.0, 50.0, 58.0], [8.0, 807.0, 50.0, 58.0]),
		] {
			words[position..position + 4].copy_from_slice(&icon);
			words[mask..mask + 4].copy_from_slice(&original.map(f32::to_bits));
			clips.apply(&mut words);
			assert_eq!(words[mask..mask + 4], expected.map(f32::to_bits));
			let mut aligned = icon;
			if original[0] == 0.0 && expected != original { aligned[0] = 20.0f32.to_bits(); }
			assert_eq!(words[position..position + 4], aligned);
		}
	}
}

#[test]
fn gutters_and_rounded_corners_keep_the_original_image() {
	let mut pixels = vec![200; 40 * 20 * 4];
	let fill = Fill { color: [10, 20, 30], alpha: 0.8, corners: [5.0; 4], margins: [2; 4], padding: [0; 4] };
	let mut layers = Backdrops::default();
	layers.0[..2].fill(Some(fill));
	layers.paint(&mut pixels, 40, true, [[0, 0, 20, 20], [20, 0, 40, 20], [0; 4], [0; 4], [0; 4], [0; 4]]);
	let pixel = |column: usize, row: usize| &pixels[(row * 40 + column) * 4..][..3];
	assert_eq!(pixel(2, 2), [200; 3]);
	assert_eq!(pixel(10, 10), [64, 56, 48]);
	for column in 18..22 { assert_eq!(pixel(column, 10), [200; 3]); }
}

#[test]
fn friends_keeps_sidebar_clips_without_a_second_chat_fill() {
	let fill = Fill { color: [0; 3], alpha: 0.8, corners: [10.0; 4], margins: [5, 5, 10, 5], padding: [0; 4] };
	let all = Backdrops([Some(fill); 6]);
	let friends = all.for_view(true);
	assert!(friends.0[..3].iter().all(Option::is_some));
	assert!(friends.0[3..].iter().all(Option::is_none));
	assert!(all.for_view(false).chat().is_some());
	let mut bounds = [[0; 4]; 6];
	bounds[2] = [73, 33, 370, 807];
	let clips = friends.list_clips(bounds);
	for (stride, pos, mask) in [(24, 12, 16), (28, 10, 14), (40, 2, 6)] {
		for (y, expected) in [(789.0, 8.0), (799.0, 0.0), (807.0, 32.0)] {
			let mut words = vec![0; stride];
			let rect = [100.0f32, y, 32.0, 32.0].map(f32::to_bits);
			words[pos..pos + 4].copy_from_slice(&rect);
			words[mask..mask + 4].copy_from_slice(&rect);
			clips.apply(&mut words);
			assert_eq!(f32::from_bits(words[mask + 3]), expected);
		}
	}
}

#[test]
fn member_rows_stay_inside_the_rounded_panel_while_scrolling() {
	let mut theme = Backdrops::default();
	theme.0[5] = Some(Fill { color: [0; 3], alpha: 0.8, corners: [0., 0., 10., 10.], margins: [0, 5, 10, 5], padding: [0, 4, 4, 4] });
	let mut bounds = [[0; 4]; 6];
	bounds[5] = [989, 82, 1254, 752];
	let clips = theme.list_clips(bounds);
	for y in (710..752).chain((710..752).rev()) {
		for (stride, pos, mask) in [(24, 12, 16), (28, 10, 14), (30, 10, 14), (40, 2, 6)] {
			let mut q = vec![0; stride];
			q[pos..pos + 4].copy_from_slice(&[1006., y as f32, 32., 32.].map(f32::to_bits));
			q[mask..mask + 4].copy_from_slice(&[1006., y as f32, 32., 32.].map(f32::to_bits));
			clips.apply(&mut q);
			assert_eq!(f32::from_bits(q[mask + 3]), (738 - y).clamp(0, 32) as f32);
			q[mask..mask + 4].copy_from_slice(&[370., 33., 884., 719.].map(f32::to_bits));
			clips.apply(&mut q);
			assert_eq!(f32::from_bits(q[mask + 3]), 705.);
			q[mask..mask + 4].copy_from_slice(&[750., 580., 440., 170.].map(f32::to_bits));
			clips.apply(&mut q);
			assert_eq!(f32::from_bits(q[mask + 3]), 158.);
		}
	}
}

#[test]
fn dm_scroll_replay_clips_extended_glyphs_in_both_directions() {
	let mut theme = Backdrops::default();
	theme.0[2] = Some(Fill { color: [0; 3], alpha: 0.8, corners: [10.; 4], margins: [5, 5, 10, 5], padding: [0; 4] });
	let mut bounds = [[0; 4]; 6];
	bounds[2] = [73, 33, 370, 807];
	let clips = theme.list_clips(bounds);
	// Adjacent letters from one live DM row had different draw orders.
	let mut pair = [0; 60];
	for (i, glyph) in pair.chunks_exact_mut(30).enumerate() {
		glyph[0] = i as u32 + 1;
		glyph[10..18].copy_from_slice(&[133. + i as f32 * 8., 796., 7., 7., 133., 788., 42., 20.].map(f32::to_bits));
	}
	clips.apply_batch(&mut pair, 30);
	assert_eq!([pair[17], pair[47]], [9f32.to_bits(); 2]);

	let positions = (760..807).chain((760..807).rev());
	for (order, y) in [1, 2, 3, 5, 12].into_iter().flat_map(|order| positions.clone().map(move |y| (order, y))) {
		let mut glyph = [0; 30];
		glyph[0] = order;
		glyph[10..18].copy_from_slice(&[133., y as f32 + 1., 8., 14., 133., y as f32, 101., 20.].map(f32::to_bits));
		glyph[22] = 1f32.to_bits();
		glyph[25] = 1f32.to_bits();
		let original = glyph;
		clips.apply_batch(&mut glyph, 30);
		assert_eq!(f32::from_bits(glyph[17]), (797 - y).clamp(0, 20) as f32);
		assert_eq!(glyph[..17], original[..17]);
		assert_eq!(glyph[18..], original[18..]);
	}
}

#[test]
fn friends_body_rounds_both_lower_corners_only() {
	let fill = Fill { color: [0; 3], alpha: 0.8, corners: [0., 0., 10., 10.], margins: [0; 4], padding: [0; 4] };
	let mut pixels = vec![200; 60 * 40 * 4];
	Backdrops::paint_body(&mut pixels, 60, false, [5, 5, 55, 35], fill);
	let at = |x: usize, y: usize| pixels[(y * 60 + x) * 4];
	assert_eq!([at(5, 5), at(54, 5), at(30, 34)], [40; 3]);
	assert_eq!([at(5, 34), at(54, 34), at(30, 35)], [200; 3]);
	for x in 0..10 { assert_eq!(at(5 + x, 34), at(54 - x, 34)); }
}

#[test]
fn shifted_dm_avatar_masks_stop_at_the_panel_edge() {
	let mut theme = Backdrops::default();
	theme.0[2] = Some(Fill { color: [0; 3], alpha: 0.8, corners: [10.; 4], margins: [5, 5, 10, 5], padding: [0; 4] });
	let mut bounds = [[0; 4]; 6];
	bounds[2] = [73, 33, 370, 807];
	let clips = theme.list_clips(bounds);
	for (top, height) in [(82., 741.), (130., 668.), (130., 673.), (130., 682.), (130., 694.), (130., 709.), (140., 705.), (154., 691.)] {
		let mut avatar = [0; 24];
		avatar[12..20].copy_from_slice(&[100., 789., 32., 32., 73., top, 297., height].map(f32::to_bits));
		clips.apply_batch(&mut avatar, 24);
		assert_eq!(f32::from_bits(avatar[17]) + f32::from_bits(avatar[19]), 797.);
	}
}

#[test]
fn scrolling_message_and_text_share_the_composer_boundary() {
	let mut theme = Backdrops::default();
	theme.0[4] = Some(Fill { color: [0; 3], alpha: 0., corners: [0.; 4], margins: [0, 5, 5, 5], padding: [0; 4] });
	let mut bounds = [[0; 4]; 6];
	bounds[4] = [370, 82, 989, 684];
	let clips = theme.list_clips(bounds);
	let mut row = [0; 40];
	row[2..10].copy_from_slice(&[375., 620., 593., 70., 375., 82., 593., 613.].map(f32::to_bits));
	clips.apply(&mut row);
	assert_eq!(f32::from_bits(row[9]), 679. - 82.);
	for y in (650..684).chain((650..684).rev()) {
		let top = y as f32;
		let expected = (679. - top).clamp(0., 20.);
		let mut quad = [0; 40];
		quad[2..10].copy_from_slice(&[375., top - 48., 593., 70., 380., top, 583., 20.].map(f32::to_bits));
		clips.apply(&mut quad);
		assert_eq!(f32::from_bits(quad[9]), expected);
		for stride in [28, 30] {
			let mut batch = vec![0; stride * 2];
			batch[10..18].copy_from_slice(&[460., top, 8., 20., 438., top, 510., 700. - top].map(f32::to_bits));
			batch[stride + 14..stride + 18].copy_from_slice(&[370., 82., 603., 618.].map(f32::to_bits));
			clips.apply_batch(&mut batch, stride);
			assert_eq!(f32::from_bits(batch[17]).min(20.), expected);
		}
	}
}

#[test]
fn split_message_fill_stops_above_input() {
	let mut theme = Backdrops::default();
	theme.0[4] = Some(Fill { color: [0; 3], alpha: 0., corners: [0.; 4], margins: [0, 5, 10, 5], padding: [0; 4] });
	let mut bounds = [[0; 4]; 6];
	bounds[4] = [370, 82, 989, 684];
	let clips = theme.list_clips(bounds);
	for (y, top, height, expected) in [(678., 681.15, 41.85, 0.), (566., 570., 153., 104.)] {
		let mut quad = [0; 40];
		quad[2..10].copy_from_slice(&[375., y, 593., 468., 379.8, top, 583.39, height].map(f32::to_bits));
		clips.apply(&mut quad);
		assert_eq!(f32::from_bits(quad[9]), expected);
	}
}

#[test]
fn padded_composer_fade_stops_at_the_message_gutter() {
	let mut theme = Backdrops::default();
	theme.0[4] = Some(Fill { color: [0; 3], alpha: 0., corners: [0.; 4], margins: [0, 5, 10, 5], padding: [0; 4] });
	let mut bounds = [[0; 4]; 6];
	bounds[4] = [370, 82, 1196, 805];
	let clips = theme.list_clips(bounds);
	let mut fade = [0; 40];
	fade[2..10].copy_from_slice(&[375., 789., 805., 16., 370., 82., 826., 791.].map(f32::to_bits));
	fade[10] = 1;
	clips.apply(&mut fade);
	assert_eq!(fade[5], 0);
	fade[3] = 795f32.to_bits();
	fade[5] = 16f32.to_bits();
	clips.apply(&mut fade);
	assert_eq!(fade[5], 0);
	for (top, width, expected) in [(795., 826., 0.), (805., 826., 0.), (795., 96., 78.), (825., 826., 78.)] {
		let mut quad = [0; 40];
		quad[2..10].copy_from_slice(&[370., top, width, 78., 370., top, width, 78.].map(f32::to_bits));
		quad[10] = 1;
		clips.apply(&mut quad);
		assert_eq!(f32::from_bits(quad[5]), expected);
	}
}
