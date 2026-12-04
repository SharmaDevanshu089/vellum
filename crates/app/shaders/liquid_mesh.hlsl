// Vellum Layout A: Frosted Liquid Mesh Card Shader
// Compiles with D3DCompile (vs_5_0 / ps_5_0) for premultiplied BGRA DirectComposition swapchain.

cbuffer MeshConstants : register(b0)
{
    float2 u_resolution;
    float  u_time;
    float  u_opacity;
    float  u_corner_radius;
    float  u_unlocked;
    float2 _pad0;
    float4 u_orbs[5];     // rgb = color, a = weight/intensity
    float4 u_rim_color;   // top-lit specular inner rim tint
};

struct VSOut
{
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

VSOut vs_main(uint vid : SV_VertexID)
{
    VSOut o;
    // Fullscreen triangle (vid = 0, 1, 2)
    float2 pos = float2((vid << 1) & 2, vid & 2);
    o.uv = pos;
    o.pos = float4(pos * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}

// Signed distance to rounded box centered at origin with half-extents `b` and corner radius `r`.
float sd_rounded_box(float2 p, float2 b, float r)
{
    float2 q = abs(p) - b + r;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

// Smooth 2D value noise for subtle domain warping.
float hash21(float2 p)
{
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float noise2(float2 p)
{
    float2 i = floor(p);
    float2 f = frac(p);
    f = f * f * (3.0 - 2.0 * f);
    float a = hash21(i);
    float b = hash21(i + float2(1.0, 0.0));
    float c = hash21(i + float2(0.0, 1.0));
    float d = hash21(i + float2(1.0, 1.0));
    return lerp(lerp(a, b, f.x), lerp(c, d, f.x), f.y);
}

float2 domain_warp(float2 uv, float t)
{
    float n1 = noise2(uv * 2.4 + float2(t * 0.11, -t * 0.08));
    float n2 = noise2(uv * 2.4 + float2(-t * 0.09, t * 0.13) + 5.2);
    return uv + 0.12 * float2(n1 - 0.5, n2 - 0.5);
}

float4 ps_main(VSOut input) : SV_Target
{
    float2 px = input.uv * u_resolution;
    float2 half_size = 0.5 * u_resolution;
    float2 p = px - half_size;

    float radius = min(u_corner_radius, min(half_size.x, half_size.y));
    float dist = sd_rounded_box(p, half_size - 1.0, radius);

    // Anti-aliased card mask
    float aa = fwidth(dist);
    float card_alpha = 1.0 - smoothstep(-aa, aa, dist);
    if (card_alpha <= 0.001)
    {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    // Domain-warped UV for 5 drifting radial orbs
    float2 wuv = domain_warp(input.uv, u_time);

    // Base deep obsidian glass
    float3 base_col = float3(0.045, 0.052, 0.075);
    float3 mesh_col = base_col;

    // 5 drifting radial orbs
    float2 orb_centers[5] = {
        float2(0.22 + 0.14 * sin(u_time * 0.23 + 0.0), 0.28 + 0.12 * cos(u_time * 0.19 + 1.1)),
        float2(0.78 + 0.12 * cos(u_time * 0.17 + 2.3), 0.25 + 0.14 * sin(u_time * 0.21 + 0.4)),
        float2(0.50 + 0.18 * sin(u_time * 0.15 + 4.1), 0.55 + 0.12 * cos(u_time * 0.25 + 2.8)),
        float2(0.25 + 0.13 * cos(u_time * 0.22 + 3.5), 0.78 + 0.11 * sin(u_time * 0.16 + 5.0)),
        float2(0.76 + 0.14 * sin(u_time * 0.20 + 1.7), 0.74 + 0.13 * cos(u_time * 0.18 + 3.9))
    };
    float orb_radii[5] = { 0.52, 0.48, 0.58, 0.46, 0.50 };

    [unroll]
    for (int i = 0; i < 5; ++i)
    {
        float2 d = wuv - orb_centers[i];
        d.x *= u_resolution.x / max(u_resolution.y, 1.0);
        float r2 = dot(d, d) / (orb_radii[i] * orb_radii[i]);
        float w = exp(-r2 * 2.2) * u_orbs[i].a;
        mesh_col += u_orbs[i].rgb * w * 0.36;
    }

    // Subtle vertical vignette for lyric legibility
    float vig = lerp(1.06, 0.86, input.uv.y);
    mesh_col *= vig;

    // 1px top-lit specular inner rim
    // Inner rim band: dist in [-1.5, 0.0]
    float rim_band = smoothstep(-1.75, -0.5, dist) * (1.0 - smoothstep(-0.5, 0.5, dist));
    float top_bias = saturate(1.25 - input.uv.y * 1.45);
    float rim_strength = rim_band * (0.14 + 0.34 * top_bias);
    mesh_col = lerp(mesh_col, u_rim_color.rgb, rim_strength);

    // Subtle unlock-mode border highlight
    if (u_unlocked > 0.5)
    {
        float unlock_rim = smoothstep(-2.5, -0.5, dist) * (1.0 - smoothstep(-0.5, 0.5, dist));
        mesh_col = lerp(mesh_col, float3(0.35, 0.85, 0.65), unlock_rim * 0.65);
    }

    // Subtle 8-bit ordered dithering to prevent banding on dark gradients
    float dither = (hash21(px + frac(u_time) * 17.0) - 0.5) / 255.0;
    mesh_col = saturate(mesh_col + dither);

    float final_alpha = saturate(0.84 * u_opacity) * card_alpha;
    // Premultiplied alpha output for DXGI_ALPHA_MODE_PREMULTIPLIED
    return float4(mesh_col * final_alpha, final_alpha);
}
