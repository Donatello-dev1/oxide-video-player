// AMD FSR 1 entry points. The vendor headers are spliced in at //@ lines by gpu.rs.
#define A_GPU 1
#define A_HLSL 1
//@ffx_a.h
Texture2D<float4> I : register(t0);
SamplerState Lin : register(s0);
RWTexture2D<float4> O : register(u0);
cbuffer C : register(b0) { float2 Src; float2 Dst; float Stops; float3 Pad; };
#ifdef PASS_EASU
#define FSR_EASU_F 1
AF4 FsrEasuRF(AF2 p) { return I.GatherRed(Lin, p, int2(0, 0)); }
AF4 FsrEasuGF(AF2 p) { return I.GatherGreen(Lin, p, int2(0, 0)); }
AF4 FsrEasuBF(AF2 p) { return I.GatherBlue(Lin, p, int2(0, 0)); }
#else
#define FSR_RCAS_F 1
#define FSR_RCAS_DENOISE 1
AF4 FsrRcasLoadF(ASU2 p) { return I.Load(int3(clamp(p, 0, int2(Dst) - 1), 0)); }
void FsrRcasInputF(inout AF1 r, inout AF1 g, inout AF1 b) {}
#endif
//@ffx_fsr1.h
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Dst))) return;
    AF3 c;
#ifdef PASS_EASU
    AU4 c0, c1, c2, c3;
    FsrEasuCon(c0, c1, c2, c3, Src.x, Src.y, Src.x, Src.y, Dst.x, Dst.y);
    FsrEasuF(c, id.xy, c0, c1, c2, c3);
#else
    AU4 k;
    FsrRcasCon(k, Stops);
    FsrRcasF(c.r, c.g, c.b, id.xy, k);
#endif
    O[id.xy] = float4(saturate(c), 1);
}
