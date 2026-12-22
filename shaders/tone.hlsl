// An HDR picture as it is kept for HDR screens (PQ, BT.2020) -> an ordinary one, for snapshots and small pictures.
Texture2D<float4> I : register(t0);
RWTexture2D<float4> O : register(u0);
cbuffer C : register(b0) { float2 Dim; float Peak; float Pad; };

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(Dim))) return;
    O[id.xy] = float4(plain(mul(To709, pqToLinear(I[id.xy].rgb) / 203.0), Peak), 1);
}
