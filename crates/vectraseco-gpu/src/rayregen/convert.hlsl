// What stands between the title's reflections and AMD's Ray Regeneration
// (`crate::rayregen`): PASS 0 writes the denoiser's inputs from the title's
// textures, PASS 1 its result in the title's form.
//
// The title traces a ray for one of the four (or for the one) full-size pixels
// under each texel of its reflection; bits 24 and 25 of the direction say which,
// and bit 29 that there is none.

cbuffer Constants : register(b0)
{
    uint2 half_size;
    uint2 full_size;
    // The view's half width and height at a depth of 1.
    float2 tangents;
    float far_plane;
    uint pad;
    // What a point's place before the camera (right, up, forward, 1) is
    // multiplied with for its depth in the frame before.
    float4 depth_before;
};

static const uint NO_RAY = 0x20000000;
static const float NOTHING_HIT = 65504.0;
static const float BRIGHTEST = 65000.0;

#if PASS == 0

Texture2D<float4> t_light : register(t0);
Texture2D<float2> t_ray : register(t1);
Texture2D<uint> t_direction : register(t2);
Texture2D<float4> t_surface : register(t3);
Texture2D<float> t_depth : register(t4);
Texture2D<float2> t_motion : register(t5);

RWTexture2D<float> u_depth : register(u0);
RWTexture2D<float4> u_motion : register(u1);
RWTexture2D<unorm float4> u_surface : register(u2);
RWTexture2D<unorm float4> u_colour : register(u3);
RWTexture2D<float4> u_light : register(u4);

[numthreads(8, 8, 1)]
void main(uint2 at : SV_DispatchThreadID)
{
    if (any(at >= half_size))
        return;
    uint direction = t_direction[at];
    uint2 ratio = max(full_size / half_size, 1);
    uint2 pixel = min(at * ratio + (uint2(direction >> 24, direction >> 25) & 1 & (ratio - 1)), full_size - 1);

    float depth = t_depth[at];
    float2 uv = (float2(pixel) + 0.5) / float2(full_size);
    float2 across = float2(uv.x * 2 - 1, 1 - uv.y * 2) * tangents * depth;
    float before = dot(float4(across, depth, 1), depth_before);
    // (the title's vectors go to the place in the frame before, in pixels)
    u_motion[at] = float4(t_motion[pixel] / float2(full_size), before - depth, 0);

    // The normal's two octahedral halves of 12 bits lie in the three bytes; the
    // denoiser takes the same halves as numbers. The fourth is the roughness.
    float4 surface = t_surface[pixel];
    uint3 bytes = uint3(surface.rgb * 255 + 0.5);
    uint packed = bytes.x | (bytes.y << 8) | (bytes.z << 16);
    u_surface[at] = float4(float2(packed & 4095, packed >> 12) / 4095.0, surface.a, 0);

    // The same for every surface: the denoiser works less well where the
    // specular colour is low, as most are, and the title applies it later.
    u_colour[at] = float4(0.5, 0.5, 0.5, 1);

    // A texel without a ray is given the light of the one beside it on the same
    // surface: a hole would part its neighbours, and its own light is none. With
    // no such neighbour it is put past the depths the denoiser is told of, which
    // leaves it out. (PASS 1 gives neither back.)
    uint2 from = at;
    bool none = (direction & NO_RAY) != 0;
    static const int2 BESIDE[4] = { int2(-1, 0), int2(1, 0), int2(0, -1), int2(0, 1) };
    [unroll] for (uint n = 0; n < 4; n++)
    {
        int2 beside = int2(at) + BESIDE[n];
        if (none && all(beside >= 0) && all(beside < int2(half_size)) && (t_direction[beside] & NO_RAY) == 0
            && abs(t_depth[beside] - depth) < 0.1 * depth)
        {
            from = beside;
            none = false;
        }
    }
    float hit = t_ray[from].x;
    u_light[at] = float4(min(max(t_light[from].rgb, 0), BRIGHTEST), hit >= 0 ? min(hit, NOTHING_HIT) : NOTHING_HIT);
    u_depth[at] = none ? far_plane * 4 : depth;
}

#else

Texture2D<float4> t_light : register(t0);
Texture2D<float4> t_made : register(t1);
Texture2D<uint> t_direction : register(t2);

RWTexture2D<float3> u_light : register(u0);

[numthreads(8, 8, 1)]
void main(uint2 at : SV_DispatchThreadID)
{
    if (any(at >= half_size))
        return;
    bool none = (t_direction[at] & NO_RAY) != 0;
    u_light[at] = none ? t_light[at].rgb : min(max(t_made[at].rgb, 0), BRIGHTEST);
}

#endif
