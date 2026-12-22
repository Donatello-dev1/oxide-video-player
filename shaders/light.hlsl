// Curves and colour spaces of HDR video. Goes before the shaders that need it.
float3 pqToLinear(float3 e) {
    float3 p = pow(saturate(e), 1.0 / 78.84375);
    return pow(max(p - 0.8359375, 0) / (18.8515625 - 18.6875 * p), 1.0 / 0.1593017578125) * 10000.0;
}
float3 linearToPq(float3 nits) {
    float3 p = pow(saturate(nits / 10000.0), 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1 + 18.6875 * p), 78.84375);
}
float3 hlgToLinear(float3 e) {
    float3 s = e <= 0.5 ? e * e / 3.0 : (exp((e - 0.55991073) / 0.17883277) + 0.28466892) / 12.0;
    float y = dot(s, float3(0.2627, 0.6780, 0.0593));
    return 1000.0 * pow(max(y, 1e-6), 0.2) * s;
}
static const float3x3 To709 = float3x3(
    1.6605, -0.5876, -0.0728,
   -0.1246,  1.1329, -0.0083,
   -0.0182, -0.1006,  1.1187);
static const float3x3 To2020 = float3x3(
    0.6274, 0.3293, 0.0433,
    0.0691, 0.9195, 0.0114,
    0.0164, 0.0880, 0.8956);
// Untouched up to the knee, then highlights roll off so that `peak` lands on `top`.
float3 roll(float3 l, float knee, float peak, float top) {
    float m = max(max(l.r, l.g), max(l.b, 1e-6));
    float over = max(m - knee, 0) / (top - knee);
    float far = max((peak - knee) / (top - knee), 1);
    float t = min(m, knee) + (top - knee) * over * (1 + over / (far * far)) / (1 + over);
    return l * (t / m);
}
// Light in units of white, in the colours of ordinary screens, as a picture for such a screen.
float3 plain(float3 l, float peak) {
    return pow(saturate(roll(max(l, 0), 0.6, peak, 1)), 1.0 / 2.2);
}
// The curve of ordinary pictures, going on above white and below black.
float3 encode(float3 c) {
    float3 a = abs(c);
    return sign(c) * (a <= 0.0031308 ? a * 12.92 : 1.055 * pow(max(a, 1e-6), 1 / 2.4) - 0.055);
}
float3 decode(float3 c) {
    float3 a = abs(c);
    return sign(c) * (a <= 0.04045 ? a / 12.92 : pow((a + 0.055) / 1.055, 2.4));
}
