// Compression clean-up: edge-preserving denoise and debanding.
Texture2D<float4> I : register(t0);
RWTexture2D<float4> O : register(u0);
cbuffer C : register(b0) { float2 Dim; float Denoise; float Deband; uint Seed; float3 Pad; };

float luma(float3 c) { return dot(c, float3(0.299, 0.587, 0.114)); }
float3 at(int2 p) { return I.Load(int3(clamp(p, 0, int2(Dim) - 1), 0)).rgb; }
uint hash(uint x) { x ^= x >> 16; x *= 0x7feb352d; x ^= x >> 15; x *= 0x846ca68b; return x ^ (x >> 16); }

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Dim))) return;
    int2 p = id.xy;
    float3 c = at(p);
    if (Denoise > 0) {
        float s = 0.015 + 0.06 * Denoise;
        float k = -0.5 / (s * s);
        float3 sum = c; float w = 1;
        [unroll] for (int y = -2; y <= 2; y++)
        [unroll] for (int x = -2; x <= 2; x++) {
            if (x == 0 && y == 0) continue;
            float3 n = at(p + int2(x, y));
            float d = luma(abs(n - c));
            float g = exp(d * d * k - 0.18 * (x * x + y * y));
            sum += n * g; w += g;
        }
        c = lerp(c, sum / w, saturate(0.4 + Denoise));
    }
    if (Deband > 0) {
        uint h = hash(p.x + p.y * 8192 + Seed * 77);
        float a = (h & 1023) / 1023.0 * 6.2831853;
        int2 o = int2(round(float2(cos(a), sin(a)) * (6 + ((h >> 10) & 15))));
        int2 q = int2(-o.y, o.x);
        float3 avg = 0.25 * (at(p + o) + at(p - o) + at(p + q) + at(p - q));
        float lim = Deband * 4.0 / 255.0;
        float3 d = abs(avg - c);
        float3 k2 = saturate(2.0 - 2.0 * d / lim);   // only very gentle slopes are treated as banding
        c = lerp(c, avg, k2);
        c += (((h >> 14) & 1023) / 1023.0 - 0.5) / 255.0;
    }
    O[p] = float4(saturate(c), 1);
}
