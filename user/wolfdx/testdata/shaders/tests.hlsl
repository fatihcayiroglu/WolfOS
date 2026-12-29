// Shaders for the tests of WolfDX. They were made with vkd3d-compiler 2.2:
//   vkd3d-compiler -x hlsl -b dxbc-tpf -p PROFILE -e ENTRY -o ENTRY.dxbc tests.hlsl
// where the profile stands before each entry.

cbuffer Scene : register(b0)
{
    float4x4 place;
    float4 tint;
    float4 list[4];
};
Texture2D picture : register(t0);
Texture2DArray layers : register(t1);
SamplerState smooth_sampler : register(s0);
SamplerComparisonState compared : register(s1);

struct Corner { float4 at : SV_Position; float4 colour : COLOR; float2 uv : TEXCOORD; };

// vs_5_0
Corner vs_plain(float3 at : POSITION, float4 colour : COLOR, float2 uv : TEXCOORD)
{
    Corner o;
    o.at = mul(place, float4(at, 1));
    o.colour = colour * tint;
    o.uv = uv;
    return o;
}
// vs_5_0: a triangle over all of the screen
Corner vs_all(uint id : SV_VertexID, uint instance : SV_InstanceID)
{
    Corner o;
    float2 uv = float2(id << 1 & 2, id & 2);
    o.at = float4(uv * float2(2, -2) + float2(-1, 1), 0.25 + 0.25 * instance, 1);
    o.colour = list[instance & 3];
    o.uv = uv;
    return o;
}
// ps_5_0
float4 ps_colour(Corner i) : SV_Target { return i.colour; }
// ps_5_0
float4 ps_picture(Corner i) : SV_Target { return picture.Sample(smooth_sampler, i.uv) * i.colour; }
// ps_5_0
float4 ps_shadow(Corner i) : SV_Target { return picture.SampleCmpLevelZero(compared, i.uv, 0.5).xxxx; }
// ps_5_0
void ps_two(Corner i, bool front : SV_IsFrontFace, out float4 one : SV_Target0, out uint4 two : SV_Target1, out float depth : SV_Depth)
{
    if (i.at.x < 2)
        discard;
    one = float4(i.at.xy, ddx(i.uv.x), ddy(i.uv.y));
    two = uint4(uint(i.at.x), front, asuint(i.at.w), 7);
    depth = i.at.y / 8;
}

// gs_5_0: a square round every point
[maxvertexcount(4)]
void gs_square(point Corner p[1], uint id : SV_PrimitiveID, inout TriangleStream<Corner> o)
{
    for (uint n = 0; n < 4; ++n)
    {
        Corner c = p[0];
        c.at.xy += float2(n & 1 ? 0.25 : -0.25, n & 2 ? -0.25 : 0.25);
        c.colour.a = id;
        o.Append(c);
    }
}

struct Record { uint a; float b; uint2 c; };
StructuredBuffer<Record> records : register(t2);
ByteAddressBuffer raw : register(t3);
Buffer<float4> texels : register(t4);
RWStructuredBuffer<Record> out_records : register(u0);
RWByteAddressBuffer out_raw : register(u1);
RWTexture2D<float4> out_picture : register(u2);
RWStructuredBuffer<uint> out_counts : register(u3);
groupshared uint sums[8];

// cs_5_0: a group adds up, waits, and everybody sees the sum
[numthreads(4, 2, 1)]
void cs_sums(uint3 id : SV_DispatchThreadID, uint3 group : SV_GroupID, uint flat : SV_GroupIndex, uint3 own : SV_GroupThreadID)
{
    sums[flat] = records[id.x].a;
    GroupMemoryBarrierWithGroupSync();
    uint all = 0;
    [loop] for (uint n = 0; n < 8; ++n)
        all += sums[n];
    Record r;
    r.a = all;
    r.b = records[id.x].b * 2;
    r.c = uint2(id.y, group.x * 100 + own.x);
    out_records[flat + group.x * 8] = r;
    uint old;
    InterlockedAdd(out_counts[0], id.x + 1, old);
    InterlockedMax(out_counts[1], id.x);
    InterlockedAdd(sums[own.y], 1);
    out_raw.Store(8 + 4 * (flat + group.x * 8), raw.Load(4 * flat));
    out_picture[id.xy] = texels[id.x] + float4(0, 0, 0, old * 0);
}

// cs_5_0: every way through
[numthreads(16, 1, 1)]
void cs_ways(uint3 id : SV_DispatchThreadID)
{
    uint x = id.x, total = 0;
    float4 held[4];
    for (uint k = 0; k < 4; ++k)
        held[k] = float4(k, x, k * x, 1);
    [loop] for (uint n = 0; n < 20; ++n)
    {
        if (n == x)
            continue;
        if (n > 2 * x + 3)
            break;
        switch (n & 3)
        {
        case 0:
            total += 1;
            break;
        case 1:
        case 2:
            total += 10;
            break;
        default:
            if (x & 1)
                break;
            total += 100;
            break;
        }
    }
    out_raw.Store4(16 * x, uint4(total, asuint(dot(held[x & 3], 1)), asuint(list[x & 3].x), x));
    if (x == 9)
        return;
    out_raw.Store(256 + 4 * x, 1);
}

// cs_5_0: what each function gives
[numthreads(1, 1, 1)]
void cs_numbers(uint3 id : SV_DispatchThreadID)
{
    float a = asfloat(raw.Load(8 * id.x)), b = asfloat(raw.Load(8 * id.x + 4));
    uint i = raw.Load(8 * id.x), j = raw.Load(8 * id.x + 4);
    uint to = id.x * 128;
    out_raw.Store4(to, asuint(float4(a + b, a * b, a / b, sqrt(a))));
    out_raw.Store4(to + 16, asuint(float4(min(a, b), max(a, b), saturate(a), frac(a))));
    out_raw.Store4(to + 32, asuint(float4(floor(a), ceil(a), trunc(a), round(a))));
    out_raw.Store4(to + 48, asuint(float4(exp2(a), log2(a), sin(a), cos(a))));
    out_raw.Store4(to + 64, uint4(i * j, i / j, i % j, i << j));
    out_raw.Store4(to + 80, uint4(asint(i) >> j, i >> j, countbits(i), firstbithigh(i)));
    out_raw.Store4(to + 96, uint4(firstbitlow(i), i ^ ~j, max(asint(i), asint(j)), min(i, j)));
    out_raw.Store4(to + 112, uint4(int(a), a < b, asuint(float(asint(i))), asuint(float(i))));
}
