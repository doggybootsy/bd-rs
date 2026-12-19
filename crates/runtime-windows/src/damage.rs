//! Background coverage within one render target upload. Each pixel needs the
//! picture once, before any translucent content is drawn over it.
pub type Rect = [u32; 4];

pub fn window_region(rect: Rect, packed: u32, width: u32, height: u32) -> Option<(Rect, Rect)> {
	let horizontal = packed as i16 as i64;
	let vertical = (packed >> 16) as i16 as i64;
	let offsets = [horizontal, vertical, horizontal, vertical];
	let limits = [width, height, width, height];
	let source: Rect = std::array::from_fn(|index| (rect[index] as i64 + offsets[index]).clamp(0, limits[index] as i64) as u32);
	if source[0] >= source[2] || source[1] >= source[3] {
		return None;
	}
	let destination = std::array::from_fn(|index| (source[index] as i64 - offsets[index]) as u32);
	Some((destination, source))
}

pub fn clipped(scissor: Option<[i32; 4]>, width: u32, height: u32) -> Option<Rect> {
	let Some([l, t, r, b]) = scissor else {
		return Some([0, 0, width, height]);
	};
	let [l, t, r, b] = [l, t, r, b].map(|v| v.max(0) as u32);
	let (r, b) = (r.min(width), b.min(height));
	(l < r && t < b).then_some([l, t, r, b])
}

#[derive(Default)]
pub struct Coverage(Vec<Rect>);

impl Coverage {
	pub fn uncovered(&self, rect: Rect) -> Vec<Rect> {
		if self.0.contains(&rect) {
			return Vec::new();
		}
		let mut pieces = vec![rect];
		let mut next = Vec::new();
		for &[x, y, right, bottom] in &self.0 {
			for [l, t, r, b] in pieces.drain(..) {
				let (a, c, d, e) = (x.max(l), y.max(t), right.min(r), bottom.min(b));
				if a >= d || c >= e {
					next.push([l, t, r, b]);
					continue;
				}
				// Full-width strips above and below, then the two sides in between.
				next.extend(
					[[l, t, r, c], [l, e, r, b], [l, c, a, e], [d, c, r, e]]
						.into_iter()
						.filter(|[l, t, r, b]| l < r && t < b),
				);
			}
			std::mem::swap(&mut pieces, &mut next);
			if pieces.is_empty() {
				break;
			}
		}
		pieces
	}

	pub fn record(&mut self, rect: Rect) {
		self.0.push(rect);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn full_window_excludes_atlas_padding() {
		let atlas = [1, 1, 1485, 893];
		assert_eq!(window_region(atlas, 0xffff_ffff, 1484, 892), Some((atlas, [0, 0, 1484, 892])));
	}

	#[test]
	fn packed_hover_samples_the_same_pixels_as_a_full_redraw() {
		let atlas = [65, 1, 123, 14];
		assert_eq!(window_region(atlas, 0x0214_048d, 1484, 892), Some((atlas, [1230, 533, 1288, 546])));
		let shifted = [500, 600, 558, 613];
		assert_eq!(window_region(shifted, 0xffbd_02da, 1484, 892), Some((shifted, [1230, 533, 1288, 546])));
	}

	#[test]
	fn crop_preserves_source_destination_alignment() {
		assert_eq!(window_region([1, 2, 20, 30], 0x0004_fffb, 10, 20), Some(([5, 2, 15, 16], [0, 6, 10, 20])));
		assert_eq!(window_region([0, 0, 4, 10], 0x0000_fffb, 10, 20), None);
	}

	#[test]
	fn empty_clips_never_become_full_copies() {
		assert_eq!(clipped(None, 100, 100), Some([0, 0, 100, 100]));
		assert_eq!(clipped(Some([0, 0, 0, 0]), 100, 100), None);
		assert_eq!(clipped(Some([-10, 0, -1, 10]), 100, 100), None);
		assert_eq!(clipped(Some([-1, 1, 101, 99]), 100, 100), Some([0, 1, 100, 99]));
	}

	#[test]
	fn packed_regions_from_phoenix_frame_nine() {
		let mut coverage = Coverage::default();
		for rect in [[1, 1, 22, 12], [1, 14, 23, 26], [101, 1, 152, 14]] {
			assert_eq!(coverage.uncovered(rect), [rect]);
			coverage.record(rect);
			assert!(coverage.uncovered(rect).is_empty());
		}
	}

	#[test]
	fn overlapping_hover_does_not_erase_earlier_content() {
		let mut coverage = Coverage::default();
		let mut pixels = [[0; 12]; 12];
		for rect in [[3, 3, 8, 8], [5, 1, 10, 7], [0, 0, 12, 12]] {
			for [l, t, r, b] in coverage.uncovered(rect) {
				for y in t..b {
					for x in l..r {
						pixels[y as usize][x as usize] += 1;
					}
				}
			}
			coverage.record(rect);
		}
		assert_eq!(pixels, [[1; 12]; 12]);
	}
}
