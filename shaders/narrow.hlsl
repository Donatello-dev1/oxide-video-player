// Ten bits to eight for the video processor of the graphics driver, once for each plane. The driver takes white as
// 255 / 255 of the sixteen bits, while the ten bits stand at the top of them, so it finds every number 1/256 too small:
// that makes the picture a little darker and, with both colour channels off their middle, a little green.
// The fine noise keeps soft passages from showing steps.
Texture2D<float2> I : register(t0);
RWTexture2D<unorm float2> O : register(u0);
cbuffer C : register(b0) { float2 Dim; };
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Dim))) return;
    float2 v = I.Load(int3(id.xy, 0)).xy * (65535.0 / 65280.0);
    float noise = frac(52.9829189 * frac(dot(float2(id.xy), float2(0.06711056, 0.00583715))));
    O[id.xy] = v + (noise - 0.5) / 255.0;
}
