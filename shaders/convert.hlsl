// Decoded YUV (NV12 / P010) -> display-referred RGB at source resolution.
Texture2D<float> YT : register(t0);
Texture2D<float2> CT : register(t1);
SamplerState Lin : register(s0);
RWTexture2D<float4> O : register(u0);
cbuffer C : register(b0) {
    float4 R0, R1, R2;   // yuv -> rgb rows, w = offset
    float2 Dim;          // visible picture size
    float2 CTexel;       // 1 / chroma texture size
    float CodeScale;     // 1 for 8 bit, 65535/65472 for P010
    uint Transfer;       // 0 SDR, 1 PQ, 2 HLG
    uint Wide;           // BT.2020 primaries
    uint Deint;          // 1 = rebuild odd lines from the even field
    float Peak;          // content peak / SDR white
    uint Rot;            // quarter turns clockwise
    uint2 Raw;           // stored picture size
    uint Keep;           // stay HDR, for an HDR screen: PQ and BT.2020
    uint3 Pad;
};

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Dim))) return;
    int2 q = id.xy, p = q;
    if (Rot == 1) p = int2(q.y, (int)Raw.y - 1 - q.x);
    else if (Rot == 2) p = int2(Raw) - 1 - q;
    else if (Rot == 3) p = int2((int)Raw.x - 1 - q.y, q.x);
    float y;
    if (Deint && (p.y & 1)) {
        int below = min(p.y + 1, (int)Raw.y - 1);
        y = 0.5 * (YT.Load(int3(p.x, p.y - 1, 0)) + YT.Load(int3(p.x, below, 0)));
    } else {
        y = YT.Load(int3(p, 0));
    }
    // 4:2:0 with left-sited chroma.
    float2 cuv = ((float2(p) + 0.5) * 0.5 + float2(0.25, 0.0)) * CTexel;
    float2 c = CT.SampleLevel(Lin, cuv, 0);
    float4 yuv = float4(float3(y, c) * CodeScale, 1);
    float3 rgb = float3(dot(R0, yuv), dot(R1, yuv), dot(R2, yuv));
    if (Transfer != 0) {
        float3 l = Transfer == 1 ? pqToLinear(rgb) : hlgToLinear(saturate(rgb));
        if (Keep) rgb = linearToPq(Wide ? max(l, 0) : mul(To2020, max(l, 0)));
        else rgb = plain((Wide ? mul(To709, l) : l) / 203.0, Peak);
    }
    O[q] = float4(saturate(rgb), 1);
}
