// Plain scalers. Mode 0 bilinear, 1 Lanczos-3 with anti-ringing (also used for every downscale).
Texture2D<float4> I : register(t0);
SamplerState Lin : register(s0);
RWTexture2D<float4> O : register(u0);
cbuffer C : register(b0) { float2 Src; float2 Dst; uint Mode; float3 Pad; };

float lz(float x) {
    x = abs(x);
    if (x < 1e-4) return 1;
    if (x >= 3) return 0;
    float a = 3.14159265 * x;
    return 3 * sin(a) * sin(a / 3) / (a * a);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Dst))) return;
    float2 uv = (id.xy + 0.5) / Dst;
    if (Mode == 0) { O[id.xy] = I.SampleLevel(Lin, uv, 0); return; }
    float2 s = clamp(Src / Dst, 1, 3);        // widen the kernel when shrinking
    float2 pos = uv * Src - 0.5;
    int2 b = int2(floor(pos));
    int2 r = int2(ceil(3 * s));
    float3 sum = 0; float w = 0;
    float3 lo = 1, hi = 0;
    [loop] for (int y = 1 - r.y; y <= r.y; y++) {
        float wy = lz((b.y + y - pos.y) / s.y);
        [loop] for (int x = 1 - r.x; x <= r.x; x++) {
            float3 c = I.Load(int3(clamp(b + int2(x, y), 0, int2(Src) - 1), 0)).rgb;
            float k = wy * lz((b.x + x - pos.x) / s.x);
            sum += c * k; w += k;
            if (x >= 0 && x <= 1 && y >= 0 && y <= 1) { lo = min(lo, c); hi = max(hi, c); }
        }
    }
    float3 c = sum / w;
    if (all(s <= 1)) c = lerp(c, clamp(c, lo, hi), 0.8);
    O[id.xy] = float4(saturate(c), 1);
}
