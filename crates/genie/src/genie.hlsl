// The shape is the one of warp.rs. Every pixel looks up where in the window it comes from.
cbuffer Frame : register(b0)
{
    float top, bottom, left, right;
    float dl, dr, from, reach;
    float until, opacity, rest0, rest1;
};
Texture2D window : register(t0);
SamplerState smooth_ : register(s0);

float4 vs(uint id : SV_VertexID) : SV_Position
{
    return float4(id == 1 ? 3 : -1, id == 2 ? 3 : -1, 0, 1);
}

// How much of a pixel lies on the inner side of an edge.
float inside(float d)
{
    return saturate(d / max(length(float2(ddx(d), ddy(d))), 0.0001) + 0.5);
}

float4 ps(float4 at : SV_Position) : SV_Target
{
    float t = saturate((at.y - from) / reach);
    float k = at.y < until ? (1 - cos(3.14159265 * t)) / 2 : 1;
    float l = left + dl * k, r = right + dr * k;
    float2 uv = float2((at.x - l) / (r - l), (at.y - top) / (bottom - top));
    float cover = inside(at.x - l) * inside(r - at.x) * inside(at.y - top) * inside(bottom - at.y);
    return window.Sample(smooth_, uv) * (cover * opacity);
}
