// Anime4K depth-to-space: adds the network's detail residual to a bilinear 2x enlargement. MIT, see LICENSES.txt
Texture2D<float4> Last : register(t0);
Texture2D<float4> Src : register(t1);
#if RGB
// The larger networks have a residual for each colour.
Texture2D<float4> Green : register(t2);
Texture2D<float4> Blue : register(t3);
#endif
SamplerState Lin : register(s0);
RWTexture2D<float4> O : register(u0);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint w, h; Last.GetDimensions(w, h);
    if (id.x >= w * 2 || id.y >= h * 2) return;
    uint2 f = id.xy & 1;
    int3 q = int3(id.xy >> 1, 0);
    uint k = f.y * 2 + f.x;
#if RGB
    float3 d = float3(Last.Load(q)[k], Green.Load(q)[k], Blue.Load(q)[k]);
#else
    float d = Last.Load(q)[k];
#endif
    float3 c = Src.SampleLevel(Lin, (id.xy + 0.5) / float2(w * 2, h * 2), 0).rgb;
    O[id.xy] = float4(saturate(c + d), 1);
}
