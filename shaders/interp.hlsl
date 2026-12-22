// Frame synthesis at time T between A (0) and B (1).
SamplerState Lin : register(s0);
#ifndef SMOOTH
#define SMOOTH 0.006
#endif
#ifndef GUESS
#define GUESS 1.5
#endif
cbuffer C : register(b0) { float2 FDim; float2 ODim; float2 Grid; float T; uint Mode; };   // Mode 0 blend, 1 motion

#if defined(PASS_PROJECT) || defined(PASS_REFINE)
Texture2D<float> A : register(t0);
Texture2D<float> B : register(t1);
RWTexture2D<float4> O : register(u0);
static float2 Ctr;
// How well the two pictures agree along a vector through this cell.
float mismatch(float2 v) {
    float s = 0;
    [unroll] for (int i = 0; i < 16; i++) {
        float2 p = Ctr + (float2(i & 3, i >> 2) - 1.5) * 2.5;
        s += abs(A.SampleLevel(Lin, (p - T * v) / FDim, 0) - B.SampleLevel(Lin, (p + (1 - T) * v) / FDim, 0));
    }
    return s / 16;
}
#endif

#if defined(PASS_PROJECT)
// For each cell of the *new* frame find the A->B vector that passes through it.
Texture2D<float2> FA : register(t2);   // A -> B on A's grid
Texture2D<float2> FB : register(t3);   // B -> A on B's grid
static float2 Best;
static float Cost;
void tryv(float2 v, float bias) {
    float s = mismatch(v) + bias;
    if (s < Cost) { Cost = s; Best = v; }
}
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Grid))) return;
    Ctr = (id.xy + 0.5) / Grid * FDim;
    Cost = 1e9; Best = 0;
    float2 cell = 8.0 / FDim, uv = Ctr / FDim;
    float2 a0 = FA.SampleLevel(Lin, uv, 0), b0 = -FB.SampleLevel(Lin, uv, 0);
    tryv(a0, 0); tryv(b0, 0); tryv(0, 0.006);
    // Follow each first guess back to where it started, so fast objects are found away from this cell.
    tryv(FA.SampleLevel(Lin, uv - T * a0 / FDim, 0), 0);
    tryv(-FB.SampleLevel(Lin, uv + (1 - T) * b0 / FDim, 0), 0);
    static const float2 N[12] = { float2(-1, 0), float2(1, 0), float2(0, -1), float2(0, 1), float2(-3, 0), float2(3, 0), float2(0, -3), float2(0, 3),
                                  float2(-7, 0), float2(7, 0), float2(0, -7), float2(0, 7) };
    [unroll] for (int i = 0; i < 12; i++) {
        tryv(FA.SampleLevel(Lin, uv + N[i] * cell, 0), 0.002);
        tryv(-FB.SampleLevel(Lin, uv + N[i] * cell, 0), 0.002);
    }
    O[id.xy] = float4(Best, Cost, 1);
}

#elif defined(PASS_REFINE)
// Neighbouring cells usually belong to the same object: take over a neighbour's vector when it explains this cell
// nearly as well and fits in better. Also tells how far the vector is from what was found: something covered or revealed
// is seen by one direction, but a vector that neither confirms is a guess. So is one whose neighbours all go elsewhere.
Texture2D<float4> V : register(t2);
Texture2D<float2> FA : register(t3);
Texture2D<float2> FB : register(t4);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Grid))) return;
    Ctr = (id.xy + 0.5) / Grid * FDim;
    float2 n[10];   // the neighbourhood, then its mean
    n[9] = 0;
    [unroll] for (int i = 0; i < 9; i++) {
        n[i] = V.Load(int3(clamp(int2(id.xy) + int2(i % 3, i / 3) - 1, 0, int2(Grid) - 1), 0)).xy;
        n[9] += n[i] / 9;
    }
    float2 best = n[4]; float cost = 1e9, fit = 0, loose = 0;
    [unroll] for (int k = 0; k < 10; k++) {
        float2 v = n[k];
        float apart = 0;
        [unroll] for (int m = 0; m < 9; m++) apart += min(length(v - n[m]), 8);
        float e = mismatch(v), c = e + SMOOTH * apart / 9;
        if (c < cost) { cost = c; best = v; fit = e; loose = apart / 9; }
    }
    float2 uv = Ctr / FDim, b = best / FDim;
    float da = length(FA.SampleLevel(Lin, uv - T * b, 0) - best), db = length(-FB.SampleLevel(Lin, uv + (1 - T) * b, 0) - best);
    float far = length(best);
    float guess = smoothstep(GUESS + 0.05 * far, 3 * GUESS + 0.15 * far, min(da, db));
    O[id.xy] = float4(best, max(fit, 0.12 * guess), max(guess, smoothstep(0.7, 2.5, loose)));
}

#else
Texture2D<float4> A : register(t0);
Texture2D<float4> B : register(t1);
Texture2D<float4> V : register(t2);
Texture2D<float2> FA : register(t3);
Texture2D<float2> FB : register(t4);
Texture2D<float> Cut : register(t5);
RWTexture2D<float4> O : register(u0);
float3 a(float2 uv) { return A.SampleLevel(Lin, uv, 0).rgb; }
float3 b(float2 uv) { return B.SampleLevel(Lin, uv, 0).rgb; }
float inside(float2 uv) { return all(uv >= 0) && all(uv <= 1) ? 1 : 0.02; }

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(ODim))) return;
    float2 uv = (id.xy + 0.5) / ODim;
    if (Mode == 0) { O[id.xy] = float4(lerp(a(uv), b(uv), T), 1); return; }
    if (Cut.Load(int3(0, 0, 0)) > 0.5) { O[id.xy] = float4(T < 0.5 ? a(uv) : b(uv), 1); return; }

    // Choose per pixel between the interpolated vector and the four nearest cells: keeps object edges crisp.
    float2 g = uv * Grid - 0.5;
    int2 c = int2(floor(g));
    float2 f = g - c;
    float2 best = 0; float cost = 1e9;
    float2 px = 1.0 / ODim;
    [unroll] for (int i = 0; i < 5; i++) {
        int2 o = int2(i & 1, (i >> 1) & 1);
        float2 v; float bias;
        if (i == 4) { v = V.SampleLevel(Lin, uv, 0).xy / FDim; bias = 0; }
        else {
            v = V.Load(int3(clamp(c + o, 0, int2(Grid) - 1), 0)).xy / FDim;
            float2 w = o ? f : 1 - f;
            bias = 0.03 * (1 - w.x * w.y);
        }
        float2 pa = uv - T * v, pb = uv + (1 - T) * v;
        float e = dot(abs(a(pa) - b(pb)), 0.25)
                + dot(abs(a(pa + float2(px.x, 0) * 1.5) - b(pb + float2(px.x, 0) * 1.5)), 0.12)
                + dot(abs(a(pa - float2(px.x, 0) * 1.5) - b(pb - float2(px.x, 0) * 1.5)), 0.12)
                + dot(abs(a(pa + float2(0, px.y) * 1.5) - b(pb + float2(0, px.y) * 1.5)), 0.12)
                + dot(abs(a(pa - float2(0, px.y) * 1.5) - b(pb - float2(0, px.y) * 1.5)), 0.12) + bias;
        if (e < cost) { cost = e; best = v; }
    }
    float2 pa = uv - T * best, pb = uv + (1 - T) * best;
    float3 ca = a(pa), cb = b(pb);
    // Where the two directions disagree something is being covered or revealed: trust the side that sees it.
    float da = length(FA.SampleLevel(Lin, pa, 0) - best * FDim);
    float db = length(-FB.SampleLevel(Lin, pb, 0) - best * FDim);
    float wa = (1 - T) * inside(pa) * exp(-0.15 * max(da - 1.5, 0)) + 1e-4;
    float wb = T * inside(pb) * exp(-0.15 * max(db - 1.5, 0)) + 1e-4;
    float3 col = lerp(ca, cb, wb / (wa + wb));
    // Some motion cannot be followed (flapping wings, flashes, shimmering texture). Bent into place it looks torn, so
    // such areas fade from one picture to the other instead.
    // So do those where the vectors are guesses, as when a drawing is replaced by quite another one. Along the edge of a
    // thing that moves they are disordered as well, but only in a thin line, not over an area.
    float bad = 0, guess = 0, area = 0;
    [unroll] for (int k = 0; k < 9; k++) {
        bad += smoothstep(0.05, 0.12, V.SampleLevel(Lin, uv + (float2(k % 3, k / 3) - 1) * 12.0 / FDim, 0).z);
        guess += V.SampleLevel(Lin, uv + (float2(k % 3, k / 3) - 1) * 20.0 / FDim, 0).w;
        area += V.SampleLevel(Lin, uv + (float2(k % 3, k / 3) - 1) * 70.0 / FDim, 0).w;
    }
    float3 d = abs(ca - cb);
    float miss = smoothstep(0.15, 0.5, max(d.r, max(d.g, d.b)));
    col = lerp(col, lerp(a(uv), b(uv), T), max(max(smoothstep(0.05, 0.4, bad / 9), smoothstep(0.1, 0.4, guess / 9) * smoothstep(0.2, 0.4, area / 9)), 0.8 * miss));
    O[id.xy] = float4(col, 1);
}
#endif
