// Motion estimation. Compiled several times, once per PASS_* define.
SamplerState Lin : register(s0);
cbuffer C : register(b0) { float2 Dim; float2 Grid; uint HasPrev; float Lambda; float2 Scale; };

#if defined(PASS_LUMA)
// RGB -> luma at flow resolution, written as RGBA so NVIDIA's engine can read it too.
Texture2D<float4> I : register(t0);
RWTexture2D<unorm float> O : register(u0);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Dim))) return;
    O[id.xy] = dot(I.SampleLevel(Lin, (id.xy + 0.5) / Dim, 0).rgb, float3(0.299, 0.587, 0.114));
}

#elif defined(PASS_HALF)
Texture2D<float> I : register(t0);
RWTexture2D<unorm float> O : register(u0);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Dim))) return;
    O[id.xy] = I.SampleLevel(Lin, (id.xy + 0.5) / Dim, 0);
}

#elif defined(PASS_MATCH)
// Coarse-to-fine block matching. Cells are 4x4 pixels, matched over an 8x8 window.
Texture2D<float> A : register(t0);
Texture2D<float> B : register(t1);
Texture2D<float2> Prev : register(t2);   // flow of the next coarser level, in that level's pixels
RWTexture2D<float2> O : register(u0);
static float2 Ctr;
static float Ref[16];
float sad(float2 v) {
    float s = 0;
    [unroll] for (int i = 0; i < 16; i++) {
        float2 o = float2(i & 3, i >> 2) * 2 - 3;
        s += abs(Ref[i] - B.SampleLevel(Lin, (Ctr + o + v) / Dim, 0));
    }
    return s / 16;
}
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Grid))) return;
    Ctr = id.xy * 4.0 + 2.0;
    [unroll] for (int i = 0; i < 16; i++)
        Ref[i] = A.SampleLevel(Lin, (Ctr + float2(i & 3, i >> 2) * 2 - 3) / Dim, 0);
    float2 best = 0, pred = 0;
    float cost = sad(0);
    if (HasPrev) {
        uint pw, ph; Prev.GetDimensions(pw, ph);
        int2 c = id.xy >> 1, lim = int2(pw, ph) - 1;
        pred = Prev.Load(int3(min(c, lim), 0)) * 2;
        cost += Lambda * length(pred);
        static const int2 N[5] = { int2(0, 0), int2(-1, 0), int2(1, 0), int2(0, -1), int2(0, 1) };
        [unroll] for (int k = 0; k < 5; k++) {
            float2 v = Prev.Load(int3(clamp(c + N[k], 0, lim), 0)) * 2;
            float e = sad(v) + Lambda * length(v - pred);
            if (e < cost) { cost = e; best = v; }
        }
    }
    float step = HasPrev ? 1.0 : 4.0;
    [loop] while (step > 0.2) {
        float2 base = best;
        [unroll] for (int n = 0; n < 9; n++) {
            if (n == 4) continue;
            float2 v = base + (float2(n % 3, n / 3) - 1) * step;
            float e = sad(v) + Lambda * length(v - pred);
            if (e < cost) { cost = e; best = v; }
        }
        step *= 0.5;
    }
    O[id.xy] = best;
}

#elif defined(PASS_NVOF)
// NVIDIA flow is signed S10.5 fixed point.
Texture2D<int2> I : register(t0);
RWTexture2D<float2> O : register(u0);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Grid))) return;
    O[id.xy] = I.Load(int3(id.xy, 0)) / 32.0;
}

#elif defined(PASS_MEDIAN)
// Vector median: keeps the neighbour that agrees best with the others. Scale converts to flow pixels.
Texture2D<float2> I : register(t0);
RWTexture2D<float2> O : register(u0);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Grid))) return;
    float2 v[9];
    [unroll] for (int i = 0; i < 9; i++)
        v[i] = I.Load(int3(clamp(int2(id.xy) + int2(i % 3, i / 3) - 1, 0, int2(Grid) - 1), 0));
    float2 best = v[4]; float cost = 1e9;
    [unroll] for (int a = 0; a < 9; a++) {
        float s = a == 4 ? -0.5 : 0;
        [unroll] for (int b = 0; b < 9; b++) s += length(v[a] - v[b]);
        if (s < cost) { cost = s; best = v[a]; }
    }
    O[id.xy] = best * Scale;
}

#elif defined(PASS_CUT)
// One number: how badly B is explained by moving A. High means a scene cut.
Texture2D<float> A : register(t0);
Texture2D<float> B : register(t1);
Texture2D<float2> F : register(t2);
RWTexture2D<float> O : register(u0);
[numthreads(1, 1, 1)]
void main() {
    float bad = 0, sum = 0;
    [loop] for (int y = 0; y < 27; y++)
    [loop] for (int x = 0; x < 48; x++) {
        float2 uv = (float2(x, y) + 0.5) / float2(48, 27);
        float2 v = F.SampleLevel(Lin, uv, 0);
        float d = abs(A.SampleLevel(Lin, uv, 0) - B.SampleLevel(Lin, uv + v / Dim, 0));
        sum += d; bad += d > 0.08;
    }
    float n = 48 * 27;
    O[uint2(0, 0)] = (bad / n > 0.45 || sum / n > 0.14) ? 1 : 0;
}
#endif
