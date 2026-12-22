// Anime4K depth-to-space: adds the network's detail residual to a bilinear 2x enlargement. MIT, see LICENSES.txt
Texture2D<float4> Last : register(t0);
Texture2D<float4> Src : register(t1);
SamplerState Lin : register(s0);
RWTexture2D<float4> O : register(u0);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint w, h; Last.GetDimensions(w, h);
    if (id.x >= w * 2 || id.y >= h * 2) return;
    uint2 f = id.xy & 1;
    float d = Last.Load(int3(id.xy >> 1, 0))[f.y * 2 + f.x];
    float3 c = Src.SampleLevel(Lin, (id.xy + 0.5) / float2(w * 2, h * 2), 0).rgb;
    O[id.xy] = float4(saturate(c + d), 1);
}
