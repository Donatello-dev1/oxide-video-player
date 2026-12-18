// Final picture: colour controls, sharpening, before/after split. Also the UI shader (PASS_UI).
SamplerState Lin : register(s0);
#ifdef PASS_UI
cbuffer C : register(b0) { float2 Screen; float2 Pad; };
Texture2D<float4> Tx : register(t0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD; float4 col : COLOR; };
V vs(float2 pos : POSITION, float2 uv : TEXCOORD, float4 col : COLOR) {
    V o; o.pos = float4(pos.x / Screen.x * 2 - 1, 1 - pos.y / Screen.y * 2, 0, 1); o.uv = uv; o.col = col; return o;
}
float4 ps(V i) : SV_Target { return i.col * Tx.Sample(Lin, i.uv); }
#elif defined(PASS_SCREEN)
// The finished window -> an HDR screen, where 1 is 80 nits.
cbuffer C : register(b0) { float White; float3 Pad; };
Texture2D<float4> Tx : register(t0);
float4 vs(uint i : SV_VertexID) : SV_Position {
    return float4(float2((i << 1) & 2, i & 2) * float2(2, -2) + float2(-1, 1), 0, 1);
}
float4 ps(float4 pos : SV_Position) : SV_Target { return float4(decode(Tx.Load(int3(pos.xy, 0)).rgb) * White / 80.0, 1); }
#else
cbuffer C : register(b0) {
    float2 Dim; float Brightness; float Contrast;
    float Saturation; float Hue; float Gamma; float Sharpen;
    float Split; uint Seed; float PeakIn; float PeakOut;   // brightest of the film and of the screen
    float White; uint Hdr; float2 Pad;                     // nits of white; the picture is PQ, BT.2020
};
Texture2D<float4> I : register(t0);
Texture2D<float4> Orig : register(t1);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD; };
V vs(uint i : SV_VertexID) {
    V o; o.uv = float2((i << 1) & 2, i & 2); o.pos = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1); return o;
}
float3 shown(float3 c) {
    if (!Hdr) return c;
    float3 l = pqToLinear(c);
    if (PeakIn > PeakOut) l = roll(l, 0.75 * PeakOut, PeakIn, PeakOut);
    return encode(mul(To709, l) / White);
}
float4 ps(V i) : SV_Target {
    float2 px = 1.0 / Dim;
    if (Split > 0 && i.uv.x < Split) {
        if (Split - i.uv.x < px.x * 2) return float4(1, 0.55, 0, 1);
        return float4(shown(Orig.SampleLevel(Lin, i.uv, 0).rgb), 1);
    }
    float3 c = I.SampleLevel(Lin, i.uv, 0).rgb;
    if (Sharpen > 0) {   // contrast-adaptive: strong on soft areas, gentle near hard edges
        float3 n = I.SampleLevel(Lin, i.uv - float2(0, px.y), 0).rgb, s = I.SampleLevel(Lin, i.uv + float2(0, px.y), 0).rgb;
        float3 w = I.SampleLevel(Lin, i.uv - float2(px.x, 0), 0).rgb, e = I.SampleLevel(Lin, i.uv + float2(px.x, 0), 0).rgb;
        float3 lo = min(c, min(min(n, s), min(w, e))), hi = max(c, max(max(n, s), max(w, e)));
        float3 k = -sqrt(saturate(min(lo, 1 - hi) / max(hi, 1e-4))) * lerp(0.05, 0.2, Sharpen);
        c = saturate((c + (n + s + w + e) * k) / (1 + 4 * k));
    }
    c = shown(c);
    c = (c - 0.5) * Contrast + 0.5 + Brightness;
    float y = dot(c, float3(0.2126, 0.7152, 0.0722));
    float cb = (c.b - y) / 1.8556, cr = (c.r - y) / 1.5748;
    float cs = cos(Hue) * Saturation, sn = sin(Hue) * Saturation;
    float u = cb * cs - cr * sn, v = cb * sn + cr * cs;
    c = float3(y + 1.5748 * v, y - 0.1873 * u - 0.4681 * v, y + 1.8556 * u);
    if (Hdr) c = sign(c) * pow(max(abs(c), 1e-6), 1.0 / Gamma);
    else c = pow(saturate(c), 1.0 / Gamma);
    float d = frac(52.9829189 * frac(dot(i.pos.xy + (Seed % 64) * 5.588238, float2(0.06711056, 0.00583715))));
    return float4(c + (d - 0.5) / (Hdr ? 1023.0 : 255.0), 1);
}
#endif
