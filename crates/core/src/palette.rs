//! Album-art color palette extraction using `image`, `kmeans_colors`, and `palette`.
//!
//! Extracts 5 contrast-safe RGBA stops (`[r, g, b, a]` in `0.0..=1.0`):
//! - `[0]`: Dark base plate
//! - `[1..=3]`: Three vivid mesh stops
//! - `[4]`: Bright bloom accent
//!
//! Falls back to a neutral dark-slate palette for greyscale or missing art.

use image::imageops::FilterType;
use kmeans_colors::{get_kmeans_hamerly, Sort};
use palette::{FromColor, Hsl, IntoColor, Lab, Srgb};

use crate::types::PaletteColors;

const SAMPLE_DIM: u32 = 48;
const KMEANS_CLUSTERS: usize = 6;
const KMEANS_MAX_ITER: usize = 20;
const KMEANS_CONVERGE: f32 = 1.0;

/// Extracts a 5-stop contrast-safe [`PaletteColors`] from encoded album art
/// bytes (PNG/JPEG/WebP). Returns [`PaletteColors::default`] if decoding fails
/// or the image is empty/greyscale.
pub fn extract_palette_from_bytes(bytes: &[u8]) -> PaletteColors {
    let Ok(img) = image::load_from_memory(bytes) else {
        return PaletteColors::default();
    };
    extract_palette_from_image(&img)
}

/// Extracts a 5-stop contrast-safe [`PaletteColors`] from a decoded [`image::DynamicImage`].
pub fn extract_palette_from_image(img: &image::DynamicImage) -> PaletteColors {
    let thumb = img
        .resize_exact(SAMPLE_DIM, SAMPLE_DIM, FilterType::Triangle)
        .to_rgb8();

    let mut labs: Vec<Lab> = Vec::with_capacity((SAMPLE_DIM * SAMPLE_DIM) as usize);
    let mut total_chroma = 0.0f32;

    for px in thumb.pixels() {
        let srgb = Srgb::new(
            px[0] as f32 / 255.0,
            px[1] as f32 / 255.0,
            px[2] as f32 / 255.0,
        );
        let lab: Lab = srgb.into_linear().into_color();
        total_chroma += (lab.a * lab.a + lab.b * lab.b).sqrt();
        labs.push(lab);
    }

    if labs.is_empty() {
        return PaletteColors::default();
    }

    // Neutral fallback when artwork is essentially greyscale.
    let avg_chroma = total_chroma / labs.len() as f32;
    if avg_chroma < 4.0 {
        return PaletteColors::default();
    }

    let result = get_kmeans_hamerly(
        KMEANS_CLUSTERS,
        KMEANS_MAX_ITER,
        KMEANS_CONVERGE,
        false,
        &labs,
        42,
    );

    let mut ranked = Lab::sort_indexed_colors(&result.centroids, &result.indices);
    if ranked.is_empty() {
        return PaletteColors::default();
    }

    // Score clusters by dominance * vibrance so vivid album accents surface
    // instead of washed-out greys or near-black backgrounds.
    ranked.sort_by(|a, b| {
        let score_a = cluster_vibrance_score(a.centroid, a.percentage);
        let score_b = cluster_vibrance_score(b.centroid, b.percentage);
        score_b.total_cmp(&score_a)
    });

    let primary = ranked[0].centroid;
    let secondary = ranked.get(1).map(|c| c.centroid).unwrap_or(primary);
    let tertiary = ranked.get(2).map(|c| c.centroid).unwrap_or(secondary);

    let base_plate = make_dark_base_plate(primary);
    let mesh_1 = make_vivid_mesh_stop(primary, 0.90);
    let mesh_2 = make_vivid_mesh_stop(secondary, 0.88);
    let mesh_3 = make_vivid_mesh_stop(tertiary, 0.86);
    let bloom = make_bright_bloom_accent(primary);

    PaletteColors {
        stops: [base_plate, mesh_1, mesh_2, mesh_3, bloom],
    }
}

fn cluster_vibrance_score(lab: Lab, percentage: f32) -> f32 {
    let chroma = (lab.a * lab.a + lab.b * lab.b).sqrt();
    let l_penalty = if lab.l < 12.0 || lab.l > 92.0 {
        0.35
    } else {
        1.0
    };
    percentage * (1.0 + chroma / 25.0) * l_penalty
}

fn lab_to_hsl(lab: Lab) -> Hsl {
    let srgb: Srgb = Srgb::from_color(lab);
    Hsl::from_color(srgb)
}

fn hsl_to_rgba(hsl: Hsl, alpha: f32) -> [f32; 4] {
    let srgb: Srgb = Srgb::from_color(hsl);
    [
        srgb.red.clamp(0.0, 1.0),
        srgb.green.clamp(0.0, 1.0),
        srgb.blue.clamp(0.0, 1.0),
        alpha.clamp(0.0, 1.0),
    ]
}

fn make_dark_base_plate(lab: Lab) -> [f32; 4] {
    let mut hsl = lab_to_hsl(lab);
    hsl.saturation = hsl.saturation.clamp(0.18, 0.45);
    hsl.lightness = hsl.lightness.clamp(0.06, 0.13);
    hsl_to_rgba(hsl, 0.92)
}

fn make_vivid_mesh_stop(lab: Lab, alpha: f32) -> [f32; 4] {
    let mut hsl = lab_to_hsl(lab);
    hsl.saturation = hsl.saturation.clamp(0.42, 0.85);
    hsl.lightness = hsl.lightness.clamp(0.24, 0.48);
    hsl_to_rgba(hsl, alpha)
}

fn make_bright_bloom_accent(lab: Lab) -> [f32; 4] {
    let mut hsl = lab_to_hsl(lab);
    hsl.saturation = hsl.saturation.clamp(0.60, 0.95);
    hsl.lightness = hsl.lightness.clamp(0.64, 0.78);
    hsl_to_rgba(hsl, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgb, RgbImage};

    #[test]
    fn invalid_or_greyscale_bytes_return_neutral_fallback() {
        assert_eq!(extract_palette_from_bytes(b"not-an-image"), PaletteColors::default());

        let grey = RgbImage::from_pixel(32, 32, Rgb([128, 128, 128]));
        let palette = extract_palette_from_image(&DynamicImage::ImageRgb8(grey));
        assert_eq!(palette, PaletteColors::default());
    }

    #[test]
    fn vivid_artwork_extracts_contrast_safe_five_stops() {
        let mut img = RgbImage::new(48, 48);
        for y in 0..48 {
            for x in 0..48 {
                let px = if x < 24 {
                    Rgb([220, 45, 90])
                } else if y < 24 {
                    Rgb([30, 140, 235])
                } else {
                    Rgb([45, 200, 150])
                };
                img.put_pixel(x, y, px);
            }
        }

        let palette = extract_palette_from_image(&DynamicImage::ImageRgb8(img));
        assert_ne!(palette, PaletteColors::default());

        // Base plate [0] is dark; bloom [4] is bright.
        let base_lum = palette.stops[0][0] + palette.stops[0][1] + palette.stops[0][2];
        let bloom_lum = palette.stops[4][0] + palette.stops[4][1] + palette.stops[4][2];
        assert!(base_lum < 0.8, "base_lum={base_lum}");
        assert!(bloom_lum > 1.3, "bloom_lum={bloom_lum}");
    }
}
