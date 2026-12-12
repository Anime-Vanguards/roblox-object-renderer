//! How a GUI's image holds its canvas and what overflows it (render::guis, notes/render.md "Past the canvas").
//!
//! A GUI that does not clip is drawn first with [`super::guis::GuiKey::margin`] around its canvas. r-interface says how far
//! its content really reaches on each side; where that is further, the image is drawn again with the room it needs on those
//! sides alone, and keeps its [`Fit`] with it, in memory and in its file. Its key stays what the GUI and the view say, so a
//! GUI that fits has the image and the file it always had.

use super::r_interface;

/// The scale a GUI's image is drawn at and the room around its canvas, device pixels: left, top, right, bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fit {
	pub(super) scale: f32,
	pub(super) margins: [u32; 4],
}

/// A margin holding `need` pixels and a little more, so that content changing every frame (a counter, a text typed out)
/// keeps its image's size: up to a multiple of an eighth of the next power of two (175 -> 192, 300 -> 320), at least 8.
fn stepped(need: u32) -> u32 {
	let step = (need.next_power_of_two() / 8).max(8);
	need.div_ceil(step) * step
}

/// Two opposite margins within `room`: what they need, else an even share, what one side leaves going to the other.
fn shared(room: u32, first: u32, second: u32) -> (u32, u32) {
	let half = room / 2;
	if first + second <= room {
		(first, second)
	} else if first <= half {
		(first, room - first)
	} else if second <= half {
		(room - second, second)
	} else {
		(half, half)
	}
}

impl Fit {
	/// Device pixels of the image of a canvas.
	pub(super) fn size(&self, canvas: [f32; 2]) -> (u32, u32) {
		r_interface::cell_size(canvas, self.scale, self.margins)
	}

	/// The image's extent in canvas fractions: (left, top, right, bottom), beyond 0..1 by the margins.
	pub(super) fn extent(&self, canvas: [f32; 2]) -> [f32; 4] {
		let [width, height] = canvas.map(|size| size * self.scale);
		let [left, top, right, bottom] = self.margins.map(|margin| margin as f32);
		[-left / width, -top / height, 1.0 + right / width, 1.0 + bottom / height]
	}

	/// Whether an image drawn with this fit has everything `wanted` asks for.
	pub(super) fn holds(&self, wanted: &Fit) -> bool {
		self.scale == wanted.scale && self.margins.iter().zip(&wanted.margins).all(|(have, want)| have >= want)
	}

	/// This fit, a GUI's own, with room for content reaching `reach` GUI pixels past its canvas (left, top, right, bottom).
	/// A side that has the room keeps it as it is. Content too far out for a texture of `largest` a side is drawn at half the
	/// scale, its layout and its text's rasters kept at `glyph_scale`; what even that does not hold is cut, both sides of the
	/// canvas alike. (A client draws all of it, wherever it ends.)
	pub(super) fn reaching(&self, canvas: [f32; 2], glyph_scale: f32, reach: [f32; 4], largest: u32) -> Fit {
		let needs = |scale: f32| reach.map(|side| if side.is_finite() && side > 0.0 { (side.min(1e6) * scale).ceil() as u32 + 1 } else { 0 });
		if needs(self.scale).iter().zip(&self.margins).all(|(need, margin)| need <= margin) {
			return *self;
		}
		let mut cut = *self;
		for scale in [self.scale, self.scale * 0.5] {
			let align = r_interface::alignment(scale, Some(glyph_scale));
			let up = |margin: u32| margin.div_ceil(align) * align;
			let own = self.margins.map(|margin| if scale == self.scale { margin } else { up(margin.div_ceil(2)) });
			let room = |round: &dyn Fn(u32) -> u32| {
				let mut margins = own;
				for (margin, need) in margins.iter_mut().zip(needs(scale)) {
					if need > *margin {
						*margin = up(round(need));
					}
				}
				Fit { scale, margins }
			};
			for fit in [room(&stepped), room(&|need| need)] {
				let (width, height) = fit.size(canvas);
				if width <= largest && height <= largest {
					return fit;
				}
				cut = fit;
			}
			let (width, height) = Fit { scale, margins: [0; 4] }.size(canvas);
			let down = |margin: u32| margin / align * align;
			let [left, top, right, bottom] = cut.margins;
			let (left, right) = shared(largest.saturating_sub(width), left, right);
			let (top, bottom) = shared(largest.saturating_sub(height), top, bottom);
			cut.margins = [left, top, right, bottom].map(down);
		}
		cut
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A GUI's own fit at `scale`: a quarter of the canvas and 8 GUI pixels a side (GuiKey::margin).
	fn own(canvas: [f32; 2], scale: f32) -> Fit {
		let [x, y] = canvas.map(|size| ((size * 0.25 + 8.0) * scale).ceil() as u32);
		Fit { scale, margins: [x, y, x, y] }
	}

	#[test]
	fn each_side_gets_its_own_room() {
		let canvas = [120.0, 40.0];
		let fit = own(canvas, 1.0);
		assert_eq!(fit.margins, [38, 18, 38, 18]);
		for (side, margin) in [(0, 192), (1, 192), (2, 192), (3, 192)] {
			let mut reach = [0.0; 4];
			reach[side] = 175.0;
			let grown = fit.reaching(canvas, 1.0, reach, 2048);
			let mut expected = fit.margins;
			expected[side] = margin;
			assert_eq!((grown.scale, grown.margins), (1.0, expected), "side {side}");
			assert!(grown.holds(&fit) && !fit.holds(&grown));
		}
	}

	#[test]
	fn content_within_its_room_changes_nothing() {
		let canvas = [120.0, 40.0];
		let fit = own(canvas, 1.5);
		for reach in [[0.0; 4], [37.0, 17.0, 37.0, 17.0], [f32::NAN, -4.0, 0.0, f32::NEG_INFINITY]] {
			assert_eq!(fit.reaching(canvas, 1.5, reach, 2048), fit, "{reach:?}");
		}
	}

	/// Content changing its reach every frame changes its image's size a few times over its whole range.
	#[test]
	fn a_changing_reach_goes_in_steps() {
		let canvas = [120.0, 40.0];
		let fit = own(canvas, 1.0);
		let mut sizes: Vec<u32> = (60..460).map(|reach| fit.reaching(canvas, 1.0, [0.0, 0.0, reach as f32, 0.0], 2048).margins[2]).collect();
		assert!(sizes.iter().zip(60..).all(|(size, reach)| *size > reach && *size as f32 <= (reach as f32 + 1.0) * 1.26 + 8.0));
		sizes.dedup();
		assert!(sizes.len() <= 14, "{sizes:?}");
	}

	#[test]
	fn too_far_out_is_drawn_at_half_the_scale_and_then_cut() {
		let canvas = [100.0, 40.0];
		let fit = own(canvas, 1.0);
		// 1,900 pixels on one side: in a texture at the GUI's own scale
		let near = fit.reaching(canvas, 1.0, [0.0, 0.0, 1900.0, 0.0], 2048);
		assert_eq!(near.scale, 1.0);
		assert!(near.margins[2] > 1900 && near.size(canvas).0 <= 2048);
		// 3,000: at half of it, all of it
		let half = fit.reaching(canvas, 1.0, [0.0, 0.0, 3000.0, 0.0], 2048);
		assert_eq!(half.scale, 0.5);
		assert!(half.margins[2] > 1500 && half.size(canvas).0 <= 2048, "{half:?}");
		// 9,000 on one side, then on both: cut at the texture's edge, the near side whole, both sides alike
		let one = fit.reaching(canvas, 1.0, [0.0, 0.0, 9000.0, 0.0], 2048);
		assert_eq!((one.scale, one.margins[0], one.size(canvas).0), (0.5, 17, 2048), "{one:?}");
		let both = fit.reaching(canvas, 1.0, [9000.0, 0.0, 9000.0, 0.0], 2048);
		assert_eq!((both.margins[0], both.size(canvas).0 <= 2048), (both.margins[2], true), "{both:?}");
	}

	/// The margins of a GUI laid out at a glyph scale stay on its layout's grid, at half the scale too.
	#[test]
	fn margins_stay_on_the_layouts_grid() {
		let canvas = [66.0, 41.0];
		for (scale, glyph_scale) in [(6.0, 1.0), (6.0, 1.5), (3.0, 1.5), (1.5, 1.5), (12.0, 1.0)] {
			let align = r_interface::alignment(scale, Some(glyph_scale));
			let fit = Fit { scale, margins: own(canvas, scale).margins.map(|margin| margin.div_ceil(align) * align) };
			for reach in [40.0, 111.0, 300.0, 900.0, 5000.0] {
				let grown = fit.reaching(canvas, glyph_scale, [0.0, 0.0, reach, reach], 2048);
				let align = r_interface::alignment(grown.scale, Some(glyph_scale));
				assert!(grown.margins.iter().all(|margin| margin % align == 0), "{scale} {glyph_scale} {reach}: {grown:?}");
				let (width, height) = grown.size(canvas);
				assert!(width <= 2048 && height <= 2048, "{scale} {glyph_scale} {reach}: {width}x{height}");
			}
		}
	}

	#[test]
	fn the_extent_is_the_margins_in_canvas_fractions() {
		let fit = Fit { scale: 1.5, margins: [30, 15, 60, 0] };
		assert_eq!(fit.extent([200.0, 100.0]), [-0.1, -0.1, 1.2, 1.0]);
		assert_eq!(fit.size([200.0, 100.0]), (390, 165));
	}
}
