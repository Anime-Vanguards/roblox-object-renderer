//! The built-in bloom and BloomEffect: everything the bloom chain (shaders/bloom.wgsl, run by
//! `Renderer::render_views`) reads, decided in one place, [`bloom_parameters`] (notes/render.md "Bloom").
//!
//! Read in a Roblox client (0.747, quality 21) from what its passes write: the resolved scene and each level
//! down and up, for Neon lines, dots, squares and lit tiles at five exposures, BloomEffects of 13 Sizes, five
//! Thresholds and three Intensities, and seven picture sizes. Its scene target keeps √(light / 4) in 10 bits a
//! channel, the light r-object's exposed radiance x over 1.9375 (a full channel is 4, x 7.75). The chain: half-size
//! levels, each texel nine bilinear reads of the finer level, the first keeping its brightest channel's excess
//! over the threshold (2; a BloomEffect's Threshold), then back up, each level adding a 3 x 3 tent of the
//! coarser one; every level an R11G11B10 float texture.

use crate::quality::Quality;
use crate::scene::Environment;
use crate::scene::environment::PostEffect;

/// The exposed radiance a full channel of a client's scene target stands for, the most a pixel shows
/// (common.wgsl `EXPOSED_CAP`): the client's display of 459 of its 10-bit levels, where nothing glows, is the
/// tone curve's at 7.75 times the level squared (mean |difference| 0.26 of 255, the rounding's own 0.25; 0.29
/// at 7.73, 0.27 at 7.77).
pub(super) const LIGHT_CAP: f32 = 7.75;
/// A client's light there (bloom.wgsl `LIGHT_AT_CAP`): its thresholds are in this light, the built-in one 2
/// (half a full channel's: a channel at 723.4 of 1023).
pub(super) const LIGHT_AT_CAP: f32 = 4.0;
const BLOOM_THRESHOLD: f32 = 2.0;
const BLOOM_SIZE: f32 = 24.0;
/// The most levels a bloom keeps
const LEVELS: usize = 5;

/// The level an eighth of the picture is among the chain's ([`Bloom::eighth`] starts there).
pub(super) const EIGHTH_LEVEL: usize = 2;

/// The bloom a view draws: every value of the chain that a scene's effects, the image's size or a graphics
/// quality level change. [`bloom_parameters`] is the one place that sets them.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Bloom {
	/// The brightest channel's excess over this (a client's light) glows
	pub threshold: f32,
	/// What the excess is multiplied by
	pub intensity: f32,
	/// Each level's weight, first to last (0 past the last level used, all 0 for no bloom)
	pub levels: [f32; LEVELS],
	/// The chain a client draws below graphics quality level 12 (crate::quality::Quality::glow 1): its first level is an
	/// eighth of the picture (`EIGHTH_LEVEL`), read from the source at once, each channel held to 1 in 8 bits, and
	/// blurred (bloom.wgsl `fs_eighth`, `fs_eighth_blur`); the levels finer than it are not drawn, the coarser ones as
	/// the whole chain's, by `levels` (the eighth itself whole whatever its weight there)
	pub eighth: bool,
}

impl Bloom {
	/// The levels the chain runs: up to the last with a weight
	pub fn level_count(&self) -> usize {
		self.levels.iter().rposition(|weight| *weight > 0.0).map_or(0, |last| last + 1)
	}
}

/// The levels a bloom of BloomEffect.Size `size` keeps in an image of `width` x `height` pixels, and their
/// weights: log2(Size / 1.75) of them in a picture as large as 1920 x 1080 (by the root of its area), one more with
/// each doubling of both sides, 1 at the least and 5 at the most, the last one partly; Sizes under 7 as 7. In the
/// client's targets, the last level's weight: at 1644 x 1116 Sizes 2, 4 and 6 keep 1.910 levels, 8 2.105, 12
/// 2.689, 16 3.105, 20 3.427, 24 3.691, 32 4.107, 40 4.428, 48 4.692, 56 4.916 and 80 all 5 (this gives 1.912,
/// 2.104, 2.689, 3.104, 3.426, 3.689, 4.104, 4.426, 4.689, 4.912, 5); the built-in bloom (Size 24) 1.270 at 320 x
/// 200, 2.516 at 800 x 450, 3.194 at 1280 x 720, 3.779 at 1920 x 1080 and 4.192 at 2560 x 1440 (1.269, 2.515,
/// 3.193, 3.778, 4.193); Size 2 at 320 x 200 and 200 x 140 one level.
fn bloom_levels(size: f32, (width, height): (u32, u32)) -> [f32; LEVELS] {
	if size <= 0.0 {
		return [0.0; LEVELS];
	}
	let picture = (width.max(1) as f32 * height.max(1) as f32).sqrt() / 1440.0;
	let count = (size.max(7.0) / 1.75 * picture).log2().clamp(1.0, LEVELS as f32);
	std::array::from_fn(|index| (count - index as f32).clamp(0.0, 1.0))
}

/// The bloom a scene draws in an image of `picture` pixels. A BloomEffect replaces the built-in bloom: the same
/// chain with its Threshold, its Size's levels and its excess times Intensity (the built-in one is a BloomEffect
/// of Threshold 2, Intensity 1, Size 24). Several BloomEffects (in the Lighting or the Camera alike) act as one of
/// their Intensities added, their largest Size and their lowest Threshold, whatever their order (bloom-combine in
/// the capture Studio, 2026-10-17: 1 + 8 at Sizes 24 and 60 matched 9 at 60 exactly, 4 + 4 matched 8, Thresholds
/// 1 and 2 matched 1, 3 and 2 matched 2, Sizes 30 and 40 matched 40; a Camera's BloomEffect and
/// ColorCorrectionEffect drew exactly as the Lighting's).
///
/// At a graphics quality level (crate::quality::Quality::glow) below 12 a client draws no glow at 1-5 and at 6-11 the
/// chain from an eighth of the picture ([`Bloom::eighth`]) under the same Threshold, Intensity and Size. Its light is held
/// to 1 there, so Neon in the dark, far over any threshold, glows the same with a BloomEffect of a lower Threshold or a
/// higher Intensity and without one (P23b's "a BloomEffect adds nothing below 12"), while light just over the threshold,
/// a sunlit wall's, takes more (P23c's "half of 12's round the sun at 11").
pub(super) fn bloom_parameters(environment: &Environment, quality: &Quality, picture: (u32, u32)) -> Bloom {
	let eighth = quality.glow < 2;
	let of = |intensity: f32, size: f32, threshold: f32| Bloom { threshold, intensity, levels: bloom_levels(if intensity > 0.0 { size } else { 0.0 }, picture), eighth };
	if quality.glow == 0 {
		return of(0.0, BLOOM_SIZE, BLOOM_THRESHOLD);
	}
	let mut combined: Option<(f32, f32, f32)> = None;
	for effect in &environment.effects {
		if let PostEffect::Bloom { intensity, size, threshold } = effect {
			let (intensity, size, threshold) = (intensity.max(0.0), *size, threshold.max(0.0));
			combined = Some(match combined {
				Some((sum, largest, lowest)) => (sum + intensity, largest.max(size), lowest.min(threshold)),
				None => (intensity, size, threshold),
			});
		}
	}
	let (intensity, size, threshold) = combined.unwrap_or((1.0, BLOOM_SIZE, BLOOM_THRESHOLD));
	of(intensity, size, threshold)
}

#[cfg(test)]
mod tests {
	use super::*;

	const PICTURE: (u32, u32) = (1644, 1116);

	fn bloom_of(effects: Vec<PostEffect>) -> Bloom {
		bloom_parameters(&Environment { effects, ..Default::default() }, &Quality::top(), PICTURE)
	}

	/// A cutscene lights its impact with a Size-60 Intensity-8 BloomEffect in the Camera over
	/// the cutscene's own Intensity-1 bloom in the Lighting: Studio draws the two as one of Intensity
	/// 9 at Size 60, in either order (bloom-combine).
	#[test]
	fn several_blooms_act_as_one() {
		let bloom = |intensity, size, threshold| PostEffect::Bloom { intensity, size, threshold };
		let one = bloom_of(vec![bloom(9.0, 60.0, 1.0)]);
		for pair in [vec![bloom(1.0, 24.0, 2.0), bloom(8.0, 60.0, 1.0)], vec![bloom(8.0, 60.0, 1.0), bloom(1.0, 24.0, 2.0)]] {
			assert_eq!(bloom_of(pair), one);
		}
		assert_eq!(bloom_of(vec![bloom(0.0, 24.0, 2.0)]).levels, [0.0; 5], "Intensity 0 removes every halo");
		assert_eq!(bloom_of(vec![bloom(0.0, 24.0, 2.0)]).level_count(), 0);
		assert_eq!(bloom_of(Vec::new()).level_count(), 4, "the built-in bloom keeps 3.69 levels");
		assert_eq!(bloom_of(vec![bloom(1.0, 24.0, 2.0)]), bloom_of(Vec::new()), "a BloomEffect of Threshold 2, Intensity 1 and Size 24 is the built-in bloom");
	}

	/// The levels a client's targets show: the last one's weight by BloomEffect.Size at 1644 x 1116, and the
	/// built-in bloom's by the picture's size.
	#[test]
	fn a_blooms_levels_go_by_its_size_and_the_pictures() {
		let count = |size: f32, picture: (u32, u32)| bloom_levels(size, picture).iter().sum::<f32>();
		for (size, levels) in [(2.0, 1.910), (6.0, 1.910), (8.0, 2.105), (12.0, 2.689), (16.0, 3.105), (24.0, 3.691), (32.0, 4.107), (56.0, 4.916), (80.0, 5.0)] {
			assert!((count(size, PICTURE) - levels).abs() < 0.006, "Size {size}: {} levels, the client {levels}", count(size, PICTURE));
		}
		for (picture, levels) in [((320, 200), 1.270), ((800, 450), 2.516), ((1280, 720), 3.194), ((1920, 1080), 3.779), ((2560, 1440), 4.192)] {
			assert!((count(24.0, picture) - levels).abs() < 0.003, "{picture:?}: {} levels, the client {levels}", count(24.0, picture));
		}
		assert_eq!(count(2.0, (200, 140)), 1.0, "one level at the least");
		assert_eq!(count(56.0, (3840, 2160)), 5.0, "five at the most");
	}

	/// By graphics quality level (a Roblox client's frames at 3, 8 and 12): no glow at 1-5, with or without a
	/// BloomEffect; at 6-11 the chain from an eighth of the picture, under the BloomEffects' Threshold, Intensity and
	/// Size as from 12 (level 8: Threshold 0.8 lights a Neon square of light 1.721 to 235 of 255 in the eighth, Intensity
	/// 0.3 holds a full one to 153, Size 8 keeps no level past the eighth and 56 two); from 12 the whole chain.
	#[test]
	fn a_quality_level_picks_its_glow() {
		let effect = vec![PostEffect::Bloom { intensity: 1.0, size: 24.0, threshold: 0.8 }];
		let at = |level: u32, effects: Vec<PostEffect>| bloom_parameters(&Environment { effects, ..Default::default() }, &Quality::new(level, false, true), PICTURE);
		assert_eq!(at(12, effect.clone()), bloom_of(effect.clone()), "12 draws the BloomEffect");
		assert_eq!(at(21, Vec::new()), bloom_of(Vec::new()));
		assert!(!at(12, Vec::new()).eighth);
		for level in [1, 5] {
			assert_eq!(at(level, effect.clone()).level_count(), 0, "level {level}: no glow");
			assert_eq!(at(level, Vec::new()).level_count(), 0, "level {level}: no glow");
		}
		for level in [6, 8, 11] {
			let (plain, low) = (at(level, Vec::new()), at(level, effect.clone()));
			assert!(plain.eighth && low.eighth, "level {level}: the chain from an eighth");
			assert_eq!((plain.threshold, plain.intensity, plain.levels), (2.0, 1.0, bloom_of(Vec::new()).levels), "level {level}: the built-in glow's");
			assert_eq!((low.threshold, low.levels), (0.8, bloom_of(effect.clone()).levels), "level {level}: the BloomEffect's Threshold and Size");
		}
		let size = |size: f32| at(8, vec![PostEffect::Bloom { intensity: 1.0, size, threshold: 2.0 }]).level_count();
		assert_eq!((size(8.0), size(24.0), size(56.0)), (3, 4, 5), "the eighth alone at Size 8, one level past it at 24, two at 56");
	}
}
