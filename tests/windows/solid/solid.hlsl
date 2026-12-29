// Shaders of solid.exe. They were made with vkd3d-compiler 2.2:
//   vkd3d-compiler -x hlsl -b dxbc-tpf -p PROFILE -e ENTRY -o ENTRY.dxbc solid.hlsl
// where the profile stands before each entry.

cbuffer Scene : register(b0)
{
    float4x4 place;
    float4 light;
};
Texture2D picture : register(t0);
SamplerState point_sampler : register(s0);

struct Corner { float4 at : SV_Position; float3 facing : NORMAL; float2 uv : TEXCOORD; };

// vs_4_0
Corner vs_solid(float3 at : POSITION, float3 facing : NORMAL, float2 uv : TEXCOORD, float2 moved : MOVED)
{
    Corner o;
    o.at = mul(place, float4(at + float3(moved, 0), 1));
    o.facing = facing;
    o.uv = uv;
    return o;
}
// ps_4_0
float4 ps_solid(Corner i) : SV_Target
{
    float lit = 0.25 + 0.75 * saturate(dot(i.facing, light.xyz));
    return float4(picture.Sample(point_sampler, i.uv).rgb * lit, 1);
}
// vs_4_0: a rectangle by its corners' numbers
float4 vs_flat(uint id : SV_VertexID) : SV_Position { return float4(id & 1 ? 0.5 : -0.5, id & 2 ? -0.5 : 0.5, 0, 1); }
// ps_4_0
float4 ps_flat() : SV_Target { return light; }

ByteAddressBuffer numbers : register(t1);
RWStructuredBuffer<uint> sums : register(u0);
// cs_4_0
[numthreads(16, 1, 1)]
void cs_squares(uint3 id : SV_DispatchThreadID)
{
    uint n = numbers.Load(id.x * 4);
    sums[id.x] = n * n + id.x;
}
