//! DirectWrite typography (`IDWriteFactory5`), critically damped spring stack,
//! depth-of-field falloff, interlude breathing dots, and UTF-8 -> UTF-16
//! hit-test mapping for per-word karaoke sweeps.

use windows::core::{w, Interface, Result, HSTRING};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteTextFormat, IDWriteTextLayout,
    IDWriteTextLayout1, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_EXTRA_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_HIT_TEST_METRICS, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_WRAP,
};

/// Exact analytical critically damped spring.
///
/// Solves `x'' + 2*omega*x' + omega^2*(x - target) = 0` unconditionally stably
/// for any time step `dt_secs`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CriticallyDampedSpring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub omega: f32,
}

impl CriticallyDampedSpring {
    pub const fn new(initial: f32, omega: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            omega,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Advances the spring by `dt_secs` and returns `true` if still settling.
    pub fn step(&mut self, dt_secs: f32) -> bool {
        let dt = dt_secs.clamp(0.0, 0.1);
        if dt <= 0.0 {
            return !self.is_settled();
        }
        let delta = self.value - self.target;
        let temp = (self.velocity + self.omega * delta) * dt;
        let exp = (-self.omega * dt).exp();
        self.value = self.target + (delta + temp) * exp;
        self.velocity = (self.velocity - self.omega * temp) * exp;

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }

    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < 0.0005 && self.velocity.abs() < 0.005
    }
}

/// Depth-of-field falloff `(blur_sigma_px, opacity)` for a lyric line at
/// signed distance `slot_delta` from the active line (`0`).
pub fn depth_falloff(slot_delta: i32) -> (f32, f32) {
    match slot_delta {
        0 => (0.0, 1.0),
        -1 => (0.75, 0.40), // Past line is dimmer than upcoming +1
        1 => (0.75, 0.55),
        -2 => (2.0, 0.20),
        2 => (2.0, 0.28),
        d if d < -2 => (3.5, 0.10),
        _ => (3.5, 0.12),
    }
}

/// Spring-animated visual state for a single lyric slot with 30ms cascade delay.
#[derive(Clone, Copy, Debug)]
pub struct LineSpringState {
    pub y_offset: CriticallyDampedSpring,
    pub scale: CriticallyDampedSpring,
    pub opacity: CriticallyDampedSpring,
    pub blur_sigma: CriticallyDampedSpring,
    pub delay_remaining_secs: f32,
}

impl LineSpringState {
    pub fn new(slot_delta: i32, y_initial: f32) -> Self {
        let (blur, op) = depth_falloff(slot_delta);
        let scale = if slot_delta == 0 { 1.0 } else { 0.94 };
        Self {
            y_offset: CriticallyDampedSpring::new(y_initial, 18.0),
            scale: CriticallyDampedSpring::new(scale, 18.0),
            opacity: CriticallyDampedSpring::new(op, 16.0),
            blur_sigma: CriticallyDampedSpring::new(blur, 16.0),
            delay_remaining_secs: 0.0,
        }
    }

    /// Sets targets for `slot_delta` with a 30ms-per-step staggered cascade delay.
    pub fn set_slot_target(&mut self, slot_delta: i32, y_target: f32, cascade_index: usize) {
        let (blur, op) = depth_falloff(slot_delta);
        let scale = if slot_delta == 0 { 1.0 } else { 0.92 };
        self.y_offset.set_target(y_target);
        self.scale.set_target(scale);
        self.opacity.set_target(op);
        self.blur_sigma.set_target(blur);
        self.delay_remaining_secs = (cascade_index as f32) * 0.030;
    }

    /// Kicks a smooth upward glide and scale/opacity transition when the active
    /// lyric line advances.
    pub fn kick_transition(&mut self, dy: f32, start_scale: f32, start_opacity: f32) {
        self.y_offset.value += dy;
        self.scale.value = start_scale;
        self.opacity.value = start_opacity;
    }

    pub fn step(&mut self, dt_secs: f32) -> bool {
        let mut active_dt = dt_secs.max(0.0);
        if self.delay_remaining_secs > 0.0 {
            if active_dt <= self.delay_remaining_secs {
                self.delay_remaining_secs -= active_dt;
                return true;
            }
            active_dt -= self.delay_remaining_secs;
            self.delay_remaining_secs = 0.0;
        }
        let a = self.y_offset.step(active_dt);
        let b = self.scale.step(active_dt);
        let c = self.opacity.step(active_dt);
        let d = self.blur_sigma.step(active_dt);
        a || b || c || d
    }
}

/// Computes `(opacity, scale)` for each of the 3 breathing interlude dots (`• • •`)
/// during instrumental breaks `>4000ms`, given `interlude_progress` in `0.0..=1.0`
/// and wall-clock `time_secs`.
pub fn interlude_dot_states(interlude_progress: f32, time_secs: f32) -> [(f32, f32); 3] {
    let p = interlude_progress.clamp(0.0, 1.0);
    let mut out = [(0.25, 0.85); 3];
    for (i, slot) in out.iter_mut().enumerate() {
        let seg_start = (i as f32) / 3.0;
        let seg_end = ((i + 1) as f32) / 3.0;
        let fill = ((p - seg_start) / (seg_end - seg_start)).clamp(0.0, 1.0);
        let breath = 0.5 + 0.5 * (time_secs * 2.6 - (i as f32) * 0.65).sin();
        let opacity = (0.28 + 0.52 * fill + 0.20 * breath).clamp(0.0, 1.0);
        let scale = 0.85 + 0.22 * fill + 0.08 * breath;
        *slot = (opacity, scale);
    }
    out
}

/// Smooth auto-fade multiplier when playback is paused/instrumental for `>3000ms`.
pub fn compute_auto_fade(paused_or_idle_ms: u64, dt_secs: f32, current_fade: f32) -> f32 {
    let target = if paused_or_idle_ms > 3000 { 0.0 } else { 1.0 };
    let speed = if target < current_fade { 1.8 } else { 5.5 };
    let next = current_fade + (target - current_fade) * (speed * dt_secs).clamp(0.0, 1.0);
    if (next - target).abs() < 0.002 {
        target
    } else {
        next
    }
}

/// Cubic ease-out `1 - (1 - p)^3` for word micro-lift (`translateY(-2px * easeOut(p))`).
pub fn ease_out_cubic(p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    1.0 - (1.0 - p).powi(3)
}

/// Converts a UTF-8 byte range `(byte_start, byte_len)` in `text` to a UTF-16
/// `(start_u16, len_u16)` range for DirectWrite `HitTestTextRange`.
pub fn utf8_range_to_utf16(text: &str, byte_start: usize, byte_len: usize) -> Option<(u32, u32)> {
    let byte_end = byte_start.saturating_add(byte_len);
    if byte_start > text.len() || byte_end > text.len() || !text.is_char_boundary(byte_start) || !text.is_char_boundary(byte_end) {
        return None;
    }
    let start_u16 = text[..byte_start].encode_utf16().count() as u32;
    let len_u16 = text[byte_start..byte_end].encode_utf16().count() as u32;
    Some((start_u16, len_u16))
}

/// Hit-tested bounding box of a single word in DIPs.
#[derive(Clone, Copy, Debug)]
pub struct WordHitBox {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// DirectWrite factory and font selection helper.
pub struct TypographyEngine {
    pub factory: IDWriteFactory5,
    pub primary_family: String,
}

impl TypographyEngine {
    pub fn new() -> Result<Self> {
        let base: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let factory: IDWriteFactory5 = base.cast()?;
        let primary_family = Self::pick_font_family(&factory);
        Ok(Self {
            factory,
            primary_family,
        })
    }

    fn pick_font_family(factory: &IDWriteFactory5) -> String {
        let mut collection = None;
        if unsafe { factory.GetSystemFontCollection(false, &mut collection, false) }.is_ok() {
            if let Some(col) = collection {
                for candidate in ["Segoe UI Variable Display", "Inter", "Segoe UI"] {
                    let wide = HSTRING::from(candidate);
                    let mut idx = 0u32;
                    let mut exists = Default::default();
                    if unsafe { col.FindFamilyName(&wide, &mut idx, &mut exists) }.is_ok()
                        && exists.as_bool()
                    {
                        return candidate.to_string();
                    }
                }
            }
        }
        "Segoe UI".to_string()
    }

    pub fn create_text_format(
        &self,
        font_size: f32,
        weight: DWRITE_FONT_WEIGHT,
        centered: bool,
    ) -> Result<IDWriteTextFormat> {
        let family = HSTRING::from(&self.primary_family);
        let fmt = unsafe {
            self.factory.CreateTextFormat(
                &family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size,
                w!("en-us"),
            )?
        };
        unsafe {
            fmt.SetTextAlignment(if centered {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            })?;
            fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            fmt.SetLineSpacing(
                DWRITE_LINE_SPACING_METHOD_UNIFORM,
                font_size * 1.38,
                font_size * 1.06,
            )?;
        }
        Ok(fmt)
    }

    /// Creates a DirectWrite `IDWriteTextLayout` with `-0.02em` tracking and native
    /// multi-script fallback.
    pub fn create_lyric_layout(
        &self,
        text: &str,
        font_size: f32,
        is_active: bool,
        max_width: f32,
        max_height: f32,
        centered: bool,
    ) -> Result<IDWriteTextLayout> {
        let weight = if is_active {
            DWRITE_FONT_WEIGHT_EXTRA_BOLD
        } else {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        };
        let fmt = self.create_text_format(font_size, weight, centered)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe {
            self.factory
                .CreateTextLayout(&utf16, &fmt, max_width.max(40.0), max_height.max(24.0))?
        };

        // Apply -0.02em character spacing via IDWriteTextLayout1
        if let Ok(layout1) = layout.cast::<IDWriteTextLayout1>() {
            let half_tracking = -0.01 * font_size;
            let range = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: utf16.len() as u32,
            };
            unsafe {
                let _ = layout1.SetCharacterSpacing(half_tracking, half_tracking, 0.0, range);
            }
        }
        Ok(layout)
    }

    pub fn create_romanized_layout(
        &self,
        text: &str,
        font_size: f32,
        max_width: f32,
        centered: bool,
    ) -> Result<IDWriteTextLayout> {
        let fmt = self.create_text_format(font_size, DWRITE_FONT_WEIGHT_MEDIUM, centered)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe {
            self.factory
                .CreateTextLayout(&utf16, &fmt, max_width.max(40.0), 48.0)?
        };
        Ok(layout)
    }

    /// Enlarges the currently sung word directly in the DirectWrite layout and
    /// widens its flanking spaces proportionally so neighboring letters never
    /// collide or clip.
    pub fn apply_active_word_scale(
        layout: &IDWriteTextLayout,
        full_text: &str,
        byte_start: usize,
        byte_len: usize,
        base_font_size: f32,
        word_scale: f32,
    ) {
        if word_scale <= 1.001 {
            return;
        }
        let Some((pos_u16, len_u16)) = utf8_range_to_utf16(full_text, byte_start, byte_len) else {
            return;
        };
        if len_u16 == 0 {
            return;
        }

        let scaled_size = base_font_size * word_scale;
        let word_range = DWRITE_TEXT_RANGE {
            startPosition: pos_u16,
            length: len_u16,
        };
        unsafe {
            let _ = layout.SetFontSize(scaled_size, word_range);
        }
        if let Ok(layout1) = layout.cast::<IDWriteTextLayout1>() {
            let half_tracking = -0.01 * scaled_size;
            unsafe {
                let _ = layout1.SetCharacterSpacing(half_tracking, half_tracking, 0.0, word_range);
            }
        }

        // Expand flanking whitespace font size proportionally to word_scale
        // so the enlarged word gets clean breathing room on both sides.
        let space_size = base_font_size * (1.0 + (word_scale - 1.0) * 0.75);
        if byte_start > 0 {
            if let Some(prev_ch) = full_text[..byte_start].chars().next_back() {
                if prev_ch.is_whitespace() {
                    let ch_u16 = prev_ch.len_utf16() as u32;
                    if pos_u16 >= ch_u16 {
                        unsafe {
                            let _ = layout.SetFontSize(
                                space_size,
                                DWRITE_TEXT_RANGE {
                                    startPosition: pos_u16 - ch_u16,
                                    length: ch_u16,
                                },
                            );
                        }
                    }
                }
            }
        }
        let byte_end = byte_start.saturating_add(byte_len);
        if byte_end < full_text.len() {
            if let Some(next_ch) = full_text[byte_end..].chars().next() {
                if next_ch.is_whitespace() {
                    let ch_u16 = next_ch.len_utf16() as u32;
                    unsafe {
                        let _ = layout.SetFontSize(
                            space_size,
                            DWRITE_TEXT_RANGE {
                                startPosition: pos_u16 + len_u16,
                                length: ch_u16,
                            },
                        );
                    }
                }
            }
        }
    }

    /// Measures the actual height of a text layout in DIPs.
    pub fn measure_height(layout: &IDWriteTextLayout) -> f32 {
        let mut metrics = Default::default();
        if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
            metrics.height
        } else {
            24.0
        }
    }

    /// Hit-tests a UTF-8 word slice inside `layout` to get bounding boxes for
    /// feathered karaoke gradient sweep + micro-lift.
    pub fn hit_test_word(
        layout: &IDWriteTextLayout,
        full_text: &str,
        byte_start: usize,
        byte_len: usize,
        origin_x: f32,
        origin_y: f32,
    ) -> Vec<WordHitBox> {
        let Some((pos_u16, len_u16)) = utf8_range_to_utf16(full_text, byte_start, byte_len) else {
            return Vec::new();
        };
        if len_u16 == 0 {
            return Vec::new();
        }
        let mut buf = vec![DWRITE_HIT_TEST_METRICS::default(); 4];
        let mut actual_count = 0u32;
        let res = unsafe {
            layout.HitTestTextRange(pos_u16, len_u16, origin_x, origin_y, Some(&mut buf), &mut actual_count)
        };
        if res.is_err() && actual_count as usize > buf.len() {
            buf.resize(actual_count as usize, DWRITE_HIT_TEST_METRICS::default());
            let _ = unsafe {
                layout.HitTestTextRange(
                    pos_u16,
                    len_u16,
                    origin_x,
                    origin_y,
                    Some(&mut buf),
                    &mut actual_count,
                )
            };
        }
        buf.into_iter()
            .take(actual_count as usize)
            .map(|m| WordHitBox {
                left: m.left,
                top: m.top,
                width: m.width,
                height: m.height,
            })
            .collect()
    }

    /// Creates a compact UI text format for the unlock-mode mini-toolbar.
    pub fn create_ui_layout(&self, text: &str, font_size: f32, max_width: f32) -> Result<IDWriteTextLayout> {
        let fmt = self.create_text_format(font_size, DWRITE_FONT_WEIGHT_BOLD, true)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.factory
                .CreateTextLayout(&utf16, &fmt, max_width, 28.0)
        }
    }
}
