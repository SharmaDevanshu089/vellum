//! In-process `hudhook` `ImguiRenderLoop` implementation that reads
//! [`VellumSharedState`](vellum_ipc::VellumSharedState) lock-free each frame
//! and draws Layout A (frosted card) or Layout B (borderless shadowed text)
//! via [`imgui::DrawListMut`].

use std::time::{Duration, Instant};

use hudhook::imgui::{self, Context, Io, Ui};
use hudhook::{ImguiRenderLoop, MessageFilter, RenderContext};
use vellum_ipc::{ActiveWord, SharedStateReader, VellumSharedPayload, MAX_ACTIVE_WORDS};

const OPEN_RETRY_INTERVAL: Duration = Duration::from_millis(500);
const SEQLOCK_MAX_SPINS: usize = 4;

/// In-process ImGui render loop invoked inside the hooked game's `Present` /
/// `SwapBuffers` call.
pub struct VellumHookRenderer {
    reader: Option<SharedStateReader>,
    last_open_attempt: Option<Instant>,
    last_payload: VellumSharedPayload,
}

impl Default for VellumHookRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl VellumHookRenderer {
    /// Creates a new renderer, eagerly attempting to open the default shared
    /// memory mapping if the Vellum daemon has already created it.
    pub fn new() -> Self {
        let reader = SharedStateReader::open_default().ok();
        Self {
            reader,
            last_open_attempt: Some(Instant::now()),
            last_payload: VellumSharedPayload::default(),
        }
    }

    fn poll_payload(&mut self) -> VellumSharedPayload {
        if self.reader.is_none() {
            let should_retry = self
                .last_open_attempt
                .map(|t| t.elapsed() >= OPEN_RETRY_INTERVAL)
                .unwrap_or(true);
            if should_retry {
                self.last_open_attempt = Some(Instant::now());
                self.reader = SharedStateReader::open_default().ok();
            }
        }

        if let Some(reader) = &self.reader {
            if let Some(snapshot) = reader.try_read(SEQLOCK_MAX_SPINS) {
                self.last_payload = snapshot;
            }
        }

        self.last_payload
    }
}

impl ImguiRenderLoop for VellumHookRenderer {
    fn initialize<'a>(
        &'a mut self,
        ctx: &mut Context,
        _render_context: &'a mut dyn RenderContext,
    ) {
        // Never write `imgui.ini` into the hooked game's working directory.
        ctx.set_ini_filename(None);
    }

    fn message_filter(&self, _io: &Io) -> MessageFilter {
        // Never intercept or block keyboard/mouse input from the game.
        MessageFilter::empty()
    }

    fn render(&mut self, ui: &mut Ui) {
        let payload = self.poll_payload();
        if payload.overlay_visible == 0 || payload.overall_opacity <= 0.01 {
            return;
        }

        let opacity = payload.overall_opacity.clamp(0.0, 1.0);
        let prev = payload.prev.as_str();
        let active = payload.active.as_str();
        let romanized = payload.romanized.as_str();
        let next1 = payload.next1.as_str();
        let next2 = payload.next2.as_str();
        let interlude = payload.interlude_active != 0;

        let has_any_text = !prev.is_empty()
            || !active.is_empty()
            || !romanized.is_empty()
            || !next1.is_empty()
            || !next2.is_empty();
        if !has_any_text && !interlude {
            return;
        }

        let [disp_w, disp_h] = ui.io().display_size;
        if disp_w <= 1.0 || disp_h <= 1.0 {
            return;
        }

        let line_h = ui.text_line_height_with_spacing().max(18.0);
        let pad_x = 24.0;
        let pad_y = 16.0;

        let mut max_text_w = 240.0_f32;
        for line in [prev, active, romanized, next1, next2] {
            if !line.is_empty() {
                let [w, _] = ui.calc_text_size(line);
                max_text_w = max_text_w.max(w);
            }
        }

        let card_w = (max_text_w + pad_x * 2.0).min((disp_w - 32.0).max(240.0));
        let mut line_count = 0usize;
        if !prev.is_empty() {
            line_count += 1;
        }
        if !active.is_empty() {
            line_count += 1;
        }
        if !romanized.is_empty() {
            line_count += 1;
        }
        if !next1.is_empty() {
            line_count += 1;
        }
        if !next2.is_empty() {
            line_count += 1;
        }
        let interlude_h = if interlude { 22.0 } else { 0.0 };
        let card_h = pad_y * 2.0 + (line_count as f32) * line_h + interlude_h;

        let card_x = ((disp_w - card_w) * 0.5).max(16.0);
        let card_y = (disp_h * 0.80 - card_h * 0.5).clamp(16.0, (disp_h - card_h - 16.0).max(16.0));
        let center_x = card_x + card_w * 0.5;

        let draw = ui.get_foreground_draw_list();
        let borderless = payload.layout_mode == 1;

        let bg_primary = scale_alpha(payload.palette_rgba[0], 0.84 * opacity);
        let bg_accent = scale_alpha(payload.palette_rgba[1], 0.72 * opacity);
        let text_active = scale_alpha(payload.palette_rgba[2], opacity);
        let text_muted = scale_alpha(payload.palette_rgba[3], opacity);
        let accent_highlight = scale_alpha(payload.palette_rgba[4], opacity);

        if !borderless {
            // Layout A: Frosted card with album-palette gradient tint & 1px specular rim.
            let p1 = [card_x, card_y];
            let p2 = [card_x + card_w, card_y + card_h];
            draw.add_rect(p1, p2, bg_primary)
                .rounding(18.0)
                .filled(true)
                .build();

            // Subtle inner accent wash.
            draw.add_rect(
                [card_x + 2.0, card_y + 2.0],
                [card_x + card_w - 2.0, card_y + card_h * 0.45],
                scale_alpha(bg_accent, 0.22),
            )
            .rounding(16.0)
            .filled(true)
            .build();

            // 1px top-lit specular inner rim.
            draw.add_rect(
                [card_x + 0.5, card_y + 0.5],
                [card_x + card_w - 0.5, card_y + card_h - 0.5],
                [1.0, 1.0, 1.0, 0.16 * opacity],
            )
            .rounding(18.0)
            .thickness(1.0)
            .filled(false)
            .build();
        }

        let mut cursor_y = card_y + pad_y;

        if !prev.is_empty() {
            draw_centered_line(
                &draw,
                ui,
                center_x,
                cursor_y,
                prev,
                scale_alpha(text_muted, 0.42),
                borderless,
                opacity,
            );
            cursor_y += line_h;
        }

        if !active.is_empty() {
            draw_active_karaoke_line(
                &draw,
                ui,
                center_x,
                cursor_y,
                active,
                &payload.active_words,
                payload.active_word_count,
                text_active,
                scale_alpha(text_muted, 0.72),
                accent_highlight,
                borderless,
                opacity,
            );
            cursor_y += line_h;
        }

        if !romanized.is_empty() {
            draw_centered_line(
                &draw,
                ui,
                center_x,
                cursor_y,
                romanized,
                scale_alpha(text_muted, 0.70),
                borderless,
                opacity,
            );
            cursor_y += line_h;
        }

        if !next1.is_empty() {
            draw_centered_line(
                &draw,
                ui,
                center_x,
                cursor_y,
                next1,
                scale_alpha(text_muted, 0.55),
                borderless,
                opacity,
            );
            cursor_y += line_h;
        }

        if !next2.is_empty() {
            draw_centered_line(
                &draw,
                ui,
                center_x,
                cursor_y,
                next2,
                scale_alpha(text_muted, 0.28),
                borderless,
                opacity,
            );
            cursor_y += line_h;
        }

        if interlude {
            draw_interlude_dots(
                &draw,
                center_x,
                cursor_y + 8.0,
                payload.interlude_progress,
                accent_highlight,
                opacity,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_centered_line(
    draw: &imgui::DrawListMut<'_>,
    ui: &Ui,
    center_x: f32,
    y: f32,
    text: &str,
    color: [f32; 4],
    borderless_shadow: bool,
    opacity: f32,
) {
    let [text_w, _] = ui.calc_text_size(text);
    let x = center_x - text_w * 0.5;
    if borderless_shadow {
        let shadow = [0.0, 0.0, 0.0, 0.65 * opacity];
        draw.add_text([x + 1.5, y + 1.5], shadow, text);
        draw.add_text([x, y + 2.0], [0.0, 0.0, 0.0, 0.40 * opacity], text);
    }
    draw.add_text([x, y], color, text);
}

#[allow(clippy::too_many_arguments)]
fn draw_active_karaoke_line(
    draw: &imgui::DrawListMut<'_>,
    ui: &Ui,
    center_x: f32,
    y: f32,
    text: &str,
    words: &[ActiveWord; MAX_ACTIVE_WORDS],
    word_count: u32,
    active_color: [f32; 4],
    upcoming_color: [f32; 4],
    accent_color: [f32; 4],
    borderless_shadow: bool,
    opacity: f32,
) {
    let count = (word_count as usize).min(MAX_ACTIVE_WORDS);
    if count == 0 {
        draw_centered_line(
            draw,
            ui,
            center_x,
            y,
            text,
            active_color,
            borderless_shadow,
            opacity,
        );
        return;
    }

    let [total_w, _] = ui.calc_text_size(text);
    let mut cursor_x = center_x - total_w * 0.5;
    let mut byte_cursor = 0usize;

    for word in &words[..count] {
        let start = (word.byte_start as usize).min(text.len());
        let end = start.saturating_add(word.byte_len as usize).min(text.len());

        if !text.is_char_boundary(start) || !text.is_char_boundary(end) || start >= end {
            continue;
        }

        if start > byte_cursor && text.is_char_boundary(byte_cursor) {
            let gap = &text[byte_cursor..start];
            let gap_color = if word.progress > 0.0 {
                active_color
            } else {
                upcoming_color
            };
            draw_text_with_optional_shadow(draw, cursor_x, y, gap, gap_color, borderless_shadow, opacity);
            cursor_x += ui.calc_text_size(gap)[0];
        }

        let segment = &text[start..end];
        let p = word.progress.clamp(0.0, 1.0);
        let word_color = if p >= 0.999 {
            active_color
        } else if p <= 0.001 {
            upcoming_color
        } else {
            lerp_rgba(upcoming_color, accent_color, p)
        };

        let lift_y = if p > 0.0 && p < 1.0 {
            -2.0 * ease_out_cubic(p)
        } else {
            0.0
        };

        let [seg_w, seg_h] = ui.calc_text_size(segment);
        if p > 0.0 && p < 1.0 {
            // Subtle accent underline/bloom for the currently sweeping word.
            draw.add_rect(
                [cursor_x, y + seg_h - 1.0],
                [cursor_x + seg_w * p, y + seg_h + 1.0],
                scale_alpha(accent_color, 0.75),
            )
            .rounding(1.0)
            .filled(true)
            .build();
        }

        draw_text_with_optional_shadow(
            draw,
            cursor_x,
            y + lift_y,
            segment,
            word_color,
            borderless_shadow,
            opacity,
        );
        cursor_x += seg_w;
        byte_cursor = end;
    }

    if byte_cursor < text.len() && text.is_char_boundary(byte_cursor) {
        let tail = &text[byte_cursor..];
        draw_text_with_optional_shadow(
            draw,
            cursor_x,
            y,
            tail,
            upcoming_color,
            borderless_shadow,
            opacity,
        );
    }
}

fn draw_text_with_optional_shadow(
    draw: &imgui::DrawListMut<'_>,
    x: f32,
    y: f32,
    text: &str,
    color: [f32; 4],
    borderless_shadow: bool,
    opacity: f32,
) {
    if borderless_shadow {
        draw.add_text([x + 1.5, y + 1.5], [0.0, 0.0, 0.0, 0.65 * opacity], text);
    }
    draw.add_text([x, y], color, text);
}

fn draw_interlude_dots(
    draw: &imgui::DrawListMut<'_>,
    center_x: f32,
    center_y: f32,
    progress: f32,
    accent_color: [f32; 4],
    opacity: f32,
) {
    let spacing = 16.0;
    let phase_base = progress.clamp(0.0, 1.0) * std::f32::consts::TAU;
    for i in 0..3 {
        let offset = (i as f32 - 1.0) * spacing;
        let pulse = 0.5 + 0.5 * (phase_base + (i as f32) * 0.9).sin();
        let radius = 3.2 + 2.3 * pulse;
        let dot_color = scale_alpha(accent_color, (0.35 + 0.65 * pulse) * opacity);
        draw.add_circle([center_x + offset, center_y], radius, dot_color)
            .filled(true)
            .build();
    }
}

#[inline]
pub(crate) fn scale_alpha(rgba: [f32; 4], factor: f32) -> [f32; 4] {
    [rgba[0], rgba[1], rgba[2], (rgba[3] * factor).clamp(0.0, 1.0)]
}

#[inline]
pub(crate) fn lerp_rgba(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

#[inline]
pub(crate) fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_cubic_bounds() {
        assert!((ease_out_cubic(0.0) - 0.0).abs() < 1e-6);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-6);
        assert!(ease_out_cubic(0.5) > 0.5);
    }

    #[test]
    fn lerp_rgba_interpolates_cleanly() {
        let a = [0.0, 0.0, 0.0, 0.2];
        let b = [1.0, 0.5, 0.25, 1.0];
        let mid = lerp_rgba(a, b, 0.5);
        assert!((mid[0] - 0.5).abs() < 1e-6);
        assert!((mid[1] - 0.25).abs() < 1e-6);
        assert!((mid[2] - 0.125).abs() < 1e-6);
        assert!((mid[3] - 0.6).abs() < 1e-6);
    }
}
