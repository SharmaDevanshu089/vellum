//! Direct2D + D3D11 overlay renderer for Layout A (Frosted Mesh Card),
//! Layout B (Borderless HUD), depth-of-field Gaussian blur, per-word karaoke
//! gradient sweep, interlude breathing dots, and unlock-mode mini-toolbar.

use vellum_core::types::{LayoutMode, OverlaySnapshot, PaletteColors};
use vellum_ipc::ActiveWord;
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1Brush, ID2D1GradientStopCollection, ID2D1LinearGradientBrush,
    ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_BRUSH_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE;
use windows_numerics::{Matrix3x2, Vector2};

use super::gpu::{GpuContext, MeshConstants, PaletteCrossfade};
use super::typography::{
    compute_auto_fade, ease_out_cubic, interlude_dot_states, LineSpringState, TypographyEngine,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarAction {
    ToggleLayout,
    CycleSize,
    OffsetEarlier,
    OffsetLater,
    CycleOpacity,
    OpenCompanion,
    LockOverlay,
}

#[derive(Clone, Copy, Debug)]
pub struct ToolbarButton {
    pub action: ToolbarAction,
    pub label: &'static str,
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl ToolbarButton {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

/// Computes clickable mini-toolbar button rectangles in DIPs for Unlock mode.
pub fn mini_toolbar_buttons(width: f32, _height: f32) -> [ToolbarButton; 7] {
    let labels = [
        (ToolbarAction::ToggleLayout, "Layout"),
        (ToolbarAction::CycleSize, "Size"),
        (ToolbarAction::OffsetEarlier, "-50ms"),
        (ToolbarAction::OffsetLater, "+50ms"),
        (ToolbarAction::CycleOpacity, "Opacity"),
        (ToolbarAction::OpenCompanion, "Settings"),
        (ToolbarAction::LockOverlay, "Lock"),
    ];
    let gap = 5.0_f32;
    let avail = (width - 24.0).max(210.0);
    let btn_w = ((avail - gap * (labels.len() as f32 - 1.0)) / (labels.len() as f32)).clamp(42.0, 66.0);
    let btn_h = 24.0_f32;
    let total_w = (labels.len() as f32) * btn_w + ((labels.len() - 1) as f32) * gap;
    let start_x = ((width - total_w) * 0.5).max(12.0);
    let top = 10.0_f32;

    let mut out = [ToolbarButton {
        action: ToolbarAction::ToggleLayout,
        label: "",
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    }; 7];

    for (i, (action, label)) in labels.iter().enumerate() {
        let left = start_x + (i as f32) * (btn_w + gap);
        out[i] = ToolbarButton {
            action: *action,
            label,
            left,
            top,
            right: left + btn_w,
            bottom: top + btn_h,
        };
    }
    out
}

/// Input state consumed by [`OverlayRenderer::render_frame`].
pub struct RenderFrameInput<'a> {
    pub snapshot: &'a OverlaySnapshot,
    pub active_words: &'a [ActiveWord],
    pub show_interlude_dots: bool,
    pub enable_word_karaoke: bool,
    pub enable_word_scale: bool,
    pub word_scale_factor: f32,
    pub enable_word_borders: bool,
    pub enable_card_border: bool,
    pub enable_adaptive_colors: bool,
    pub shadow_intensity: f32,
    pub enable_line_animations: bool,
    pub enable_depth_blur: bool,
    pub enable_auto_fade: bool,
    pub enable_romanization: bool,
}

fn mul_matrix3x2(a: Matrix3x2, b: Matrix3x2) -> Matrix3x2 {
    Matrix3x2 {
        M11: a.M11 * b.M11 + a.M12 * b.M21,
        M12: a.M11 * b.M12 + a.M12 * b.M22,
        M21: a.M21 * b.M11 + a.M22 * b.M21,
        M22: a.M21 * b.M12 + a.M22 * b.M22,
        M31: a.M31 * b.M11 + a.M32 * b.M21 + b.M31,
        M32: a.M31 * b.M12 + a.M32 * b.M22 + b.M32,
    }
}

pub struct OverlayRenderer {
    pub gpu: GpuContext,
    pub typo: TypographyEngine,
    pub palette_fade: PaletteCrossfade,
    // Slots: 0 = prev, 1 = active, 2 = next1, 3 = next2
    slots: [LineSpringState; 4],
    last_active_key: Option<String>,
    word_scales: Vec<f32>,
    anim_time_secs: f32,
    paused_ms: u64,
    auto_fade: f32,
    scratch_bmp: Option<ID2D1Bitmap1>,
    scratch_size: (u32, u32),
}

impl OverlayRenderer {
    pub fn new(gpu: GpuContext) -> Result<Self> {
        let typo = TypographyEngine::new()?;
        let slots = [
            LineSpringState::new(-1, 28.0),
            LineSpringState::new(0, 72.0),
            LineSpringState::new(1, 132.0),
            LineSpringState::new(2, 174.0),
        ];
        Ok(Self {
            gpu,
            typo,
            palette_fade: PaletteCrossfade::default(),
            slots,
            last_active_key: None,
            word_scales: Vec::new(),
            anim_time_secs: 0.0,
            paused_ms: 0,
            auto_fade: 1.0,
            scratch_bmp: None,
            scratch_size: (0, 0),
        })
    }

    pub fn resize(&mut self, width: u32, height: u32, dpi: f32) -> Result<()> {
        self.scratch_bmp = None;
        self.scratch_size = (0, 0);
        self.gpu.resize(width, height, dpi)
    }

    fn ensure_scratch_bitmap(&mut self) -> Result<ID2D1Bitmap1> {
        let size = (self.gpu.width.max(1), self.gpu.height.max(1));
        if let Some(bmp) = &self.scratch_bmp {
            if self.scratch_size == size {
                return Ok(bmp.clone());
            }
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: self.gpu.dpi,
            dpiY: self.gpu.dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        let bmp = unsafe {
            self.gpu.d2d_context.CreateBitmap(
                D2D_SIZE_U {
                    width: size.0,
                    height: size.1,
                },
                None,
                0,
                &props,
            )?
        };
        self.scratch_bmp = Some(bmp.clone());
        self.scratch_size = size;
        Ok(bmp)
    }

    /// Steps animations and renders a single frame. Returns `true` if the overlay
    /// is actively animating and wants VSync-paced frames, or `false` if idle.
    pub fn render_frame(&mut self, input: &RenderFrameInput<'_>, dt_secs: f32) -> Result<bool> {
        let snap = input.snapshot;
        self.anim_time_secs += dt_secs;
        let target_palette = if input.enable_adaptive_colors {
            snap.palette
        } else {
            PaletteColors::default()
        };
        self.palette_fade.set_target(target_palette);
        let palette_anim = self.palette_fade.update(dt_secs);

        // Track pause/instrumental auto-fade (>3000ms)
        if !snap.playing && !snap.unlocked {
            self.paused_ms = self.paused_ms.saturating_add((dt_secs * 1000.0) as u64);
        } else {
            self.paused_ms = 0;
        }
        let prev_fade = self.auto_fade;
        self.auto_fade = if snap.unlocked || !input.enable_auto_fade {
            1.0
        } else {
            compute_auto_fade(self.paused_ms, dt_secs, self.auto_fade)
        };
        let fade_anim = (self.auto_fade - prev_fade).abs() > 0.0001;

        let dip_w = (self.gpu.width as f32) * 96.0 / self.gpu.dpi.max(96.0);
        let dip_h = (self.gpu.height as f32) * 96.0 / self.gpu.dpi.max(96.0);
        let ui_scale = ((dip_w / 520.0) * (dip_h / 240.0))
            .sqrt()
            .clamp(0.80, 2.20);

        // Trigger 30ms staggered upward glide cascade when active lyric line changes
        let base_y = if snap.unlocked { 44.0 } else { 22.0 * ui_scale };
        let y_prev = base_y;
        let y_active = base_y + 38.0 * ui_scale;
        let y_next1 = base_y + 104.0 * ui_scale;
        let y_next2 = base_y + 144.0 * ui_scale;

        if snap.active_line != self.last_active_key {
            self.last_active_key = snap.active_line.clone();
            self.word_scales.clear();
            if input.enable_line_animations {
                let slide = 28.0 * ui_scale;
                self.slots[0].kick_transition(slide, 1.02, 0.72);
                self.slots[1].kick_transition(slide, 0.90, 0.55);
                self.slots[2].kick_transition(slide * 1.15, 0.88, 0.30);
                self.slots[3].kick_transition(slide * 1.25, 0.86, 0.08);
            }
            self.slots[0].set_slot_target(-1, y_prev, 0);
            self.slots[1].set_slot_target(0, y_active, 1);
            self.slots[2].set_slot_target(1, y_next1, 2);
            self.slots[3].set_slot_target(2, y_next2, 3);
        } else {
            self.slots[0].y_offset.set_target(y_prev);
            self.slots[1].y_offset.set_target(y_active);
            self.slots[2].y_offset.set_target(y_next1);
            self.slots[3].y_offset.set_target(y_next2);
        }

        let mut springs_anim = false;
        for slot in &mut self.slots {
            if slot.step(if input.enable_line_animations { dt_secs } else { 1.0 }) {
                springs_anim = true;
            }
        }

        // Smoothly crossfade word scales so as one word shrinks, the next grows
        // at the same rate, keeping total line width steady.
        let word_count = input.active_words.len();
        if self.word_scales.len() != word_count {
            self.word_scales.resize(word_count, 1.0);
        }
        let lerp_alpha = (1.0 - (-16.0 * dt_secs).exp()).clamp(0.0, 1.0);
        let mut word_scale_anim = false;
        for (i, word) in input.active_words.iter().enumerate() {
            let p = word.progress.clamp(0.0, 1.0);
            let target = if input.enable_word_karaoke
                && input.enable_word_scale
                && p > 0.005
                && p < 0.995
            {
                input.word_scale_factor.clamp(1.0, 1.5)
            } else {
                1.0
            };
            let cur = &mut self.word_scales[i];
            *cur += (target - *cur) * lerp_alpha;
            if (*cur - target).abs() > 0.002 {
                word_scale_anim = true;
            } else {
                *cur = target;
            }
        }

        let effective_opacity = if !snap.overlay_visible || snap.paused_by_user {
            0.0
        } else {
            (snap.overall_opacity * self.auto_fade).clamp(0.0, 1.0)
        };
        let palette = *self.palette_fade.current();

        // Pass 1: Background (Layout A HLSL liquid mesh vs Layout B transparent)
        if effective_opacity > 0.005 && snap.layout_mode == LayoutMode::FrostedMeshCard {
            let constants = MeshConstants {
                resolution: [self.gpu.width as f32, self.gpu.height as f32],
                time: self.anim_time_secs,
                opacity: effective_opacity,
                corner_radius: 22.0 * (self.gpu.dpi / 96.0),
                unlocked: if snap.unlocked { 1.0 } else { 0.0 },
                _pad0: [0.0, 0.0],
                orbs: palette.stops,
                rim_color: [0.92, 0.96, 1.0, 1.0],
            };
            self.gpu.draw_liquid_mesh_background(&constants)?;
        } else {
            self.gpu.clear_transparent();
        }

        // Pass 2: Direct2D Typography, Shadows/Blur, Karaoke Sweep, Dots & Unlock UI
        let scratch = self.ensure_scratch_bitmap()?;
        self.gpu.begin_d2d();

        let draw_res = (|| -> Result<()> {
            if effective_opacity > 0.005 {
            if snap.layout_mode == LayoutMode::FrostedMeshCard
                && !snap.unlocked
                && input.enable_card_border
            {
                let rim_col = D2D1_COLOR_F {
                    r: (palette.stops[4][0] * 0.45 + 0.55).clamp(0.0, 1.0),
                    g: (palette.stops[4][1] * 0.45 + 0.55).clamp(0.0, 1.0),
                    b: (palette.stops[4][2] * 0.45 + 0.55).clamp(0.0, 1.0),
                    a: (0.24 * effective_opacity).clamp(0.0, 1.0),
                };
                let rim_brush: ID2D1SolidColorBrush =
                    unsafe { self.gpu.d2d_context.CreateSolidColorBrush(&rim_col, None)? };
                let rim_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 1.0,
                        top: 1.0,
                        right: dip_w - 1.0,
                        bottom: dip_h - 1.0,
                    },
                    radiusX: 21.5,
                    radiusY: 21.5,
                };
                unsafe {
                    self.gpu
                        .d2d_context
                        .DrawRoundedRectangle(&rim_rr, &rim_brush, 1.25, None);
                }
            }

            let centered = snap.layout_mode == LayoutMode::BorderlessHud;
            let pad_x = 28.0_f32 * ui_scale.clamp(0.85, 1.4);
            let max_w = (dip_w - pad_x * 2.0).max(80.0);
            let anchor_x = if centered { dip_w * 0.5 } else { pad_x };

            if snap.interlude_active && input.show_interlude_dots {
                self.draw_interlude_dots(dip_w, dip_h * 0.5, effective_opacity, &palette.stops[4])?;
            } else {
                let lines = [
                    (0usize, snap.prev_line.as_deref(), false),
                    (1usize, snap.active_line.as_deref(), true),
                    (2usize, snap.next_line_1.as_deref(), false),
                    (3usize, snap.next_line_2.as_deref(), false),
                ];

                for (idx, maybe_text, is_active) in lines {
                    let Some(text) = maybe_text else {
                        continue;
                    };
                    if text.is_empty() {
                        continue;
                    }
                    let slot = self.slots[idx];
                    let line_alpha = (slot.opacity.value * effective_opacity).clamp(0.0, 1.0);
                    if line_alpha <= 0.01 {
                        continue;
                    }
                    let font_size = if is_active {
                        24.0 * ui_scale
                    } else {
                        16.5 * ui_scale
                    };
                    let layout = self.typo.create_lyric_layout(
                        text,
                        font_size,
                        is_active,
                        max_w,
                        84.0 * ui_scale,
                        centered,
                    )?;
                    if is_active
                        && input.enable_word_karaoke
                        && input.enable_word_scale
                        && !input.active_words.is_empty()
                    {
                        for (i, word) in input.active_words.iter().enumerate() {
                            let word_scale = self.word_scales.get(i).copied().unwrap_or(1.0);
                            if word_scale > 1.002 {
                                TypographyEngine::apply_active_word_scale(
                                    &layout,
                                    text,
                                    word.byte_start as usize,
                                    word.byte_len as usize,
                                    font_size,
                                    word_scale,
                                );
                            }
                        }
                    }
                    let y = slot.y_offset.value;
                    let blur = if input.enable_depth_blur {
                        slot.blur_sigma.value
                    } else {
                        0.0
                    };
                    let line_scale = if input.enable_line_animations {
                        slot.scale.value.clamp(0.75, 1.15)
                    } else {
                        1.0
                    };
                    let scale_xf = Matrix3x2::scale_around(
                        line_scale,
                        line_scale,
                        Vector2::new(anchor_x, y + 14.0 * ui_scale),
                    );
                    unsafe {
                        self.gpu.d2d_context.SetTransform(&scale_xf);
                    }

                    if is_active {
                        if snap.layout_mode == LayoutMode::BorderlessHud && input.shadow_intensity > 0.01 {
                            self.draw_with_shadow(
                                &scratch,
                                &layout,
                                pad_x,
                                y,
                                line_alpha,
                                &palette.stops[4],
                                input.shadow_intensity,
                            )?;
                        }
                        if input.enable_word_karaoke && !input.active_words.is_empty() {
                            self.draw_active_karaoke_line(
                                &layout,
                                text,
                                pad_x,
                                y,
                                line_alpha,
                                input.active_words,
                                &palette.stops[2],
                                &palette.stops[4],
                                scale_xf,
                                input.enable_word_borders,
                            )?;
                        } else {
                            let color = D2D1_COLOR_F {
                                r: palette.stops[2][0],
                                g: palette.stops[2][1],
                                b: palette.stops[2][2],
                                a: line_alpha,
                            };
                            let brush: ID2D1SolidColorBrush =
                                unsafe { self.gpu.d2d_context.CreateSolidColorBrush(&color, None)? };
                            let brush_base: ID2D1Brush = brush.cast()?;
                            unsafe {
                                self.gpu.d2d_context.DrawTextLayout(
                                    Vector2::new(pad_x, y),
                                    &layout,
                                    &brush_base,
                                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                                );
                            }
                        }

                        if input.enable_romanization {
                            if let Some(rom) = snap.romanized_line.as_deref() {
                                if !rom.is_empty() {
                                    let active_h = TypographyEngine::measure_height(&layout);
                                    let rom_layout = self.typo.create_romanized_layout(
                                        rom,
                                        13.0 * ui_scale,
                                        max_w,
                                        centered,
                                    )?;
                                    let rom_col = D2D1_COLOR_F {
                                        r: palette.stops[3][0],
                                        g: palette.stops[3][1],
                                        b: palette.stops[3][2],
                                        a: (0.75 * line_alpha).clamp(0.0, 1.0),
                                    };
                                    let rom_brush: ID2D1SolidColorBrush = unsafe {
                                        self.gpu.d2d_context.CreateSolidColorBrush(&rom_col, None)?
                                    };
                                    let rom_base: ID2D1Brush = rom_brush.cast()?;
                                    unsafe {
                                        self.gpu.d2d_context.DrawTextLayout(
                                            Vector2::new(pad_x, y + active_h + 2.0 * ui_scale),
                                            &rom_layout,
                                            &rom_base,
                                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                                        );
                                    }
                                }
                            }
                        }
                    } else {
                        let col = D2D1_COLOR_F {
                            r: palette.stops[3][0],
                            g: palette.stops[3][1],
                            b: palette.stops[3][2],
                            a: line_alpha,
                        };
                        if blur > 0.1 {
                            self.draw_blurred_text(&scratch, &layout, pad_x, y, col, blur)?;
                        } else {
                            let brush: ID2D1SolidColorBrush =
                                unsafe { self.gpu.d2d_context.CreateSolidColorBrush(&col, None)? };
                            let brush_base: ID2D1Brush = brush.cast()?;
                            unsafe {
                                self.gpu.d2d_context.DrawTextLayout(
                                    Vector2::new(pad_x, y),
                                    &layout,
                                    &brush_base,
                                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                                );
                            }
                        }
                    }

                    unsafe {
                        self.gpu.d2d_context.SetTransform(&Matrix3x2::identity());
                    }
                }
            }
        }

            if snap.unlocked {
                self.draw_unlock_chrome(dip_w, dip_h)?;
            }
            Ok(())
        })();

        let present_res = self.gpu.end_d2d_and_present();
        draw_res?;
        present_res?;

        let is_animating = springs_anim
            || word_scale_anim
            || palette_anim
            || fade_anim
            || snap.interlude_active
            || (effective_opacity > 0.01
                && (snap.playing || snap.unlocked)
                && snap.layout_mode == LayoutMode::FrostedMeshCard);
        Ok(is_animating)
    }

    fn draw_blurred_text(
        &self,
        scratch: &ID2D1Bitmap1,
        layout: &windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,
        x: f32,
        y: f32,
        color: D2D1_COLOR_F,
        sigma: f32,
    ) -> Result<()> {
        let Some(main_target) = &self.gpu.d2d_target else {
            return Ok(());
        };
        unsafe {
            self.gpu.d2d_context.SetTarget(scratch);
            self.gpu.d2d_context.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            let brush: ID2D1SolidColorBrush =
                self.gpu.d2d_context.CreateSolidColorBrush(&color, None)?;
            let brush_base: ID2D1Brush = brush.cast()?;
            self.gpu.d2d_context.DrawTextLayout(
                Vector2::new(x, y),
                layout,
                &brush_base,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            self.gpu.d2d_context.SetTarget(main_target);

            let blur_fx = self.gpu.configure_gaussian_blur(scratch, sigma)?;
            let img = blur_fx.GetOutput()?;
            self.gpu
                .d2d_context
                .DrawImage(&img, None, None, Default::default(), Default::default());
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_with_shadow(
        &self,
        scratch: &ID2D1Bitmap1,
        layout: &windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,
        x: f32,
        y: f32,
        alpha: f32,
        accent: &[f32; 4],
        shadow_intensity: f32,
    ) -> Result<()> {
        let s = shadow_intensity.clamp(0.0, 1.0);
        if s <= 0.01 {
            return Ok(());
        }
        let Some(main_target) = &self.gpu.d2d_target else {
            return Ok(());
        };
        unsafe {
            self.gpu.d2d_context.SetTarget(scratch);
            self.gpu.d2d_context.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            let mask_col = D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: alpha,
            };
            let brush: ID2D1SolidColorBrush =
                self.gpu.d2d_context.CreateSolidColorBrush(&mask_col, None)?;
            let brush_base: ID2D1Brush = brush.cast()?;
            self.gpu.d2d_context.DrawTextLayout(
                Vector2::new(x, y),
                layout,
                &brush_base,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            self.gpu.d2d_context.SetTarget(main_target);

            // Crisp dark luminance shadow scaled by shadow_intensity
            let dark_shadow = self.gpu.configure_shadow(
                scratch,
                1.5 + 4.5 * s,
                D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.85 * s * alpha,
                },
            )?;
            let dark_img = dark_shadow.GetOutput()?;
            self.gpu.d2d_context.DrawImage(
                &dark_img,
                Some(&Vector2::new(0.0, 1.0 + s)),
                None,
                Default::default(),
                Default::default(),
            );

            // Subtle ambient accent glow scaled by shadow_intensity
            let ambient = self.gpu.configure_shadow(
                scratch,
                2.0 + 10.0 * s,
                D2D1_COLOR_F {
                    r: accent[0],
                    g: accent[1],
                    b: accent[2],
                    a: 0.28 * s * alpha,
                },
            )?;
            let amb_img = ambient.GetOutput()?;
            self.gpu.d2d_context.DrawImage(
                &amb_img,
                None,
                None,
                Default::default(),
                Default::default(),
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_active_karaoke_line(
        &self,
        layout: &windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,
        text: &str,
        x: f32,
        y: f32,
        alpha: f32,
        words: &[ActiveWord],
        lit_rgba: &[f32; 4],
        accent_rgba: &[f32; 4],
        line_xf: Matrix3x2,
        enable_word_borders: bool,
    ) -> Result<()> {
        // Base un-swept line at dimmer opacity
        let base_col = D2D1_COLOR_F {
            r: lit_rgba[0],
            g: lit_rgba[1],
            b: lit_rgba[2],
            a: 0.42 * alpha,
        };
        let base_brush: ID2D1SolidColorBrush =
            unsafe { self.gpu.d2d_context.CreateSolidColorBrush(&base_col, None)? };
        let base_brush_iface: ID2D1Brush = base_brush.cast()?;
        unsafe {
            self.gpu.d2d_context.DrawTextLayout(
                Vector2::new(x, y),
                layout,
                &base_brush_iface,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }

        // Per-word feathered gradient sweep + micro-lift + accent bloom
        for word in words {
            if word.progress <= 0.001 {
                continue;
            }
            let p = word.progress.clamp(0.0, 1.0);
            let boxes = TypographyEngine::hit_test_word(
                layout,
                text,
                word.byte_start as usize,
                word.byte_len as usize,
                x,
                y,
            );
            let lift_y = -2.0 * ease_out_cubic(p);

            for hb in boxes {
                if hb.width <= 0.5 || hb.height <= 0.5 {
                    continue;
                }
                // Accent bloom on active word
                if p > 0.02 && p < 0.98 {
                    let bloom_alpha = (0.24 * (1.0 - (p * 2.0 - 1.0).abs()) * alpha).clamp(0.0, 0.35);
                    let bloom_col = D2D1_COLOR_F {
                        r: accent_rgba[0],
                        g: accent_rgba[1],
                        b: accent_rgba[2],
                        a: bloom_alpha,
                    };
                    let bloom_brush: ID2D1SolidColorBrush =
                        unsafe { self.gpu.d2d_context.CreateSolidColorBrush(&bloom_col, None)? };
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: hb.left - 3.0,
                            top: hb.top + lift_y - 1.0,
                            right: hb.left + hb.width + 3.0,
                            bottom: hb.top + hb.height + lift_y + 1.0,
                        },
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    unsafe {
                        self.gpu.d2d_context.FillRoundedRectangle(&rr, &bloom_brush);
                    }
                }

                // Feathered linear gradient brush across the word
                let feather = 0.14_f32;
                let s0 = (p - feather).clamp(0.0, 1.0);
                let s1 = (p + feather).clamp(0.0, 1.0);
                let stops = [
                    D2D1_GRADIENT_STOP {
                        position: s0,
                        color: D2D1_COLOR_F {
                            r: lit_rgba[0],
                            g: lit_rgba[1],
                            b: lit_rgba[2],
                            a: alpha,
                        },
                    },
                    D2D1_GRADIENT_STOP {
                        position: s1,
                        color: D2D1_COLOR_F {
                            r: lit_rgba[0],
                            g: lit_rgba[1],
                            b: lit_rgba[2],
                            a: 0.0,
                        },
                    },
                ];
                let stop_col: ID2D1GradientStopCollection = unsafe {
                    self.gpu
                        .d2d_context
                        .cast::<ID2D1RenderTarget>()?
                        .CreateGradientStopCollection(
                            &stops,
                            D2D1_GAMMA_2_2,
                            D2D1_EXTEND_MODE_CLAMP,
                        )?
                };
                let grad_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2::new(hb.left, hb.top),
                    endPoint: Vector2::new(hb.left + hb.width, hb.top),
                };
                let brush_props = D2D1_BRUSH_PROPERTIES {
                    opacity: 1.0,
                    transform: Matrix3x2::identity(),
                };
                let grad_brush: ID2D1LinearGradientBrush = unsafe {
                    self.gpu.d2d_context.CreateLinearGradientBrush(
                        &grad_props,
                        Some(&brush_props),
                        &stop_col,
                    )?
                };
                let grad_iface: ID2D1Brush = grad_brush.cast()?;

                let is_current_word = p > 0.005 && p < 0.995;
                let word_xf = mul_matrix3x2(Matrix3x2::translation(0.0, lift_y), line_xf);

                let clip_rect = D2D_RECT_F {
                    left: hb.left - 1.5,
                    top: hb.top - 2.0,
                    right: hb.left + hb.width + 1.5,
                    bottom: hb.top + hb.height + 2.0,
                };
                unsafe {
                    self.gpu.d2d_context.SetTransform(&word_xf);
                    self.gpu
                        .d2d_context
                        .PushAxisAlignedClip(&clip_rect, Default::default());
                    if enable_word_borders && is_current_word {
                        let border_col = D2D1_COLOR_F {
                            r: 0.02,
                            g: 0.03,
                            b: 0.05,
                            a: (0.94 * alpha).clamp(0.0, 1.0),
                        };
                        let border_brush: ID2D1SolidColorBrush =
                            self.gpu.d2d_context.CreateSolidColorBrush(&border_col, None)?;
                        let border_iface: ID2D1Brush = border_brush.cast()?;
                        for (ox, oy) in [(-0.9, 0.0), (0.9, 0.0), (0.0, -0.9), (0.0, 0.9)] {
                            self.gpu.d2d_context.DrawTextLayout(
                                Vector2::new(x + ox, y + oy),
                                layout,
                                &border_iface,
                                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                        // Cover the glyph interior with soft lit color so the unsung
                        // right half of the gradient sweep never exposes the dark border pass.
                        let fill_col = D2D1_COLOR_F {
                            r: lit_rgba[0],
                            g: lit_rgba[1],
                            b: lit_rgba[2],
                            a: (0.52 * alpha).clamp(0.0, 1.0),
                        };
                        let fill_brush: ID2D1SolidColorBrush =
                            self.gpu.d2d_context.CreateSolidColorBrush(&fill_col, None)?;
                        let fill_iface: ID2D1Brush = fill_brush.cast()?;
                        self.gpu.d2d_context.DrawTextLayout(
                            Vector2::new(x, y),
                            layout,
                            &fill_iface,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                    self.gpu.d2d_context.DrawTextLayout(
                        Vector2::new(x, y),
                        layout,
                        &grad_iface,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                    self.gpu.d2d_context.PopAxisAlignedClip();
                    self.gpu.d2d_context.SetTransform(&line_xf);
                }
            }
        }
        Ok(())
    }

    fn draw_interlude_dots(
        &self,
        dip_w: f32,
        center_y: f32,
        opacity: f32,
        accent: &[f32; 4],
    ) -> Result<()> {
        let states = interlude_dot_states(0.5, self.anim_time_secs);
        let spacing = 22.0_f32;
        let start_x = dip_w * 0.5 - spacing;
        for (i, (dot_op, dot_scale)) in states.iter().enumerate() {
            let col = D2D1_COLOR_F {
                r: accent[0],
                g: accent[1],
                b: accent[2],
                a: (dot_op * opacity).clamp(0.0, 1.0),
            };
            let brush: ID2D1SolidColorBrush =
                unsafe { self.gpu.d2d_context.CreateSolidColorBrush(&col, None)? };
            let r = 5.5 * dot_scale;
            let ellipse = D2D1_ELLIPSE {
                point: Vector2::new(start_x + (i as f32) * spacing, center_y),
                radiusX: r,
                radiusY: r,
            };
            unsafe {
                self.gpu.d2d_context.FillEllipse(&ellipse, &brush);
            }
        }
        Ok(())
    }

    fn draw_unlock_chrome(&self, dip_w: f32, dip_h: f32) -> Result<()> {
        let border_col = D2D1_COLOR_F {
            r: 0.36,
            g: 0.88,
            b: 0.65,
            a: 0.9,
        };
        let border_brush: ID2D1SolidColorBrush =
            unsafe { self.gpu.d2d_context.CreateSolidColorBrush(&border_col, None)? };
        let frame_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 1.5,
                top: 1.5,
                right: dip_w - 1.5,
                bottom: dip_h - 1.5,
            },
            radiusX: 20.0,
            radiusY: 20.0,
        };
        unsafe {
            self.gpu
                .d2d_context
                .DrawRoundedRectangle(&frame_rr, &border_brush, 2.0, None);
        }

        // Corner & edge resize grips (8-direction visual indicators)
        let grip = 10.0_f32;
        let handles = [
            D2D_RECT_F { left: 4.0, top: 4.0, right: 4.0 + grip, bottom: 4.0 + grip },
            D2D_RECT_F { left: dip_w - 4.0 - grip, top: 4.0, right: dip_w - 4.0, bottom: 4.0 + grip },
            D2D_RECT_F { left: 4.0, top: dip_h - 4.0 - grip, right: 4.0 + grip, bottom: dip_h - 4.0 },
            D2D_RECT_F { left: dip_w - 4.0 - grip, top: dip_h - 4.0 - grip, right: dip_w - 4.0, bottom: dip_h - 4.0 },
            D2D_RECT_F { left: 3.0, top: dip_h * 0.5 - 14.0, right: 6.5, bottom: dip_h * 0.5 + 14.0 },
            D2D_RECT_F { left: dip_w - 6.5, top: dip_h * 0.5 - 14.0, right: dip_w - 3.0, bottom: dip_h * 0.5 + 14.0 },
            D2D_RECT_F { left: dip_w * 0.5 - 18.0, top: dip_h - 6.5, right: dip_w * 0.5 + 18.0, bottom: dip_h - 3.0 },
        ];
        for rect in handles {
            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: 2.5,
                radiusY: 2.5,
            };
            unsafe {
                self.gpu.d2d_context.FillRoundedRectangle(&rr, &border_brush);
            }
        }

        // Clickable mini-toolbar
        let bg_col = D2D1_COLOR_F {
            r: 0.08,
            g: 0.10,
            b: 0.14,
            a: 0.92,
        };
        let txt_col = D2D1_COLOR_F {
            r: 0.95,
            g: 0.97,
            b: 1.0,
            a: 0.98,
        };
        let bg_brush: ID2D1SolidColorBrush =
            unsafe { self.gpu.d2d_context.CreateSolidColorBrush(&bg_col, None)? };
        let txt_brush: ID2D1SolidColorBrush =
            unsafe { self.gpu.d2d_context.CreateSolidColorBrush(&txt_col, None)? };
        let txt_iface: ID2D1Brush = txt_brush.cast()?;

        for btn in mini_toolbar_buttons(dip_w, dip_h) {
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: btn.left,
                    top: btn.top,
                    right: btn.right,
                    bottom: btn.bottom,
                },
                radiusX: 6.0,
                radiusY: 6.0,
            };
            unsafe {
                self.gpu.d2d_context.FillRoundedRectangle(&rr, &bg_brush);
                self.gpu
                    .d2d_context
                    .DrawRoundedRectangle(&rr, &border_brush, 1.0, None);
            }
            let layout = self
                .typo
                .create_ui_layout(btn.label, 11.5, btn.right - btn.left)?;
            unsafe {
                self.gpu.d2d_context.DrawTextLayout(
                    Vector2::new(btn.left, btn.top + 4.0),
                    &layout,
                    &txt_iface,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
        }
        Ok(())
    }
}
