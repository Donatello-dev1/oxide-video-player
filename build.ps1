# Builds the player and puts a ready-to-run copy in .\dist
# -Share builds a copy to give away: no folder of this computer is written into oxide.exe, and the folder becomes a zip.
param([switch]$Check, [switch]$Run, [switch]$Test, [switch]$Share, [string]$Out = "dist")
$tools = "$env:USERPROFILE\Tools"
$cargo = @()
if ($Share) {
    # The last prefix that matches wins, so the home folder comes first.
    $map = [ordered]@{ "$env:USERPROFILE" = '/home'; "$env:USERPROFILE\.cargo\registry\src" = '/cargo'; "$env:USERPROFILE\.rustup" = '/rustup'; $tools = '/tools'; "$PSScriptRoot" = '/oxide' }
    $flags = ($map.GetEnumerator() | ForEach-Object { "'--remap-path-prefix=$($_.Key)=$($_.Value)'" }) -join ','
    $cargo = @('--config', "target.x86_64-pc-windows-gnullvm.rustflags=[$flags]", '--target-dir', 'target\share')
}
$ff = "$tools\ffmpeg-n9.1-latest-win64-lgpl-shared-9.1"
$llvm = "$tools\llvm-mingw-20261202-ucrt-x86_64"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$llvm\bin;$ff\bin;$env:PATH"
$env:FFMPEG_DIR = $ff
$env:LIBCLANG_PATH = "$tools\libclang\libclang-18.1.1.data\platlib\clang\native"
$res = (Get-ChildItem "$llvm\lib\clang" -Directory | Select-Object -First 1).FullName
$env:BINDGEN_EXTRA_CLANG_ARGS = "--target=x86_64-w64-mingw32 -D__IMMINTRIN_H -D__X86INTRIN_H -isystem `"$($res -replace '\\','/')/include`" -isystem `"$($llvm -replace '\\','/')/include`" -include emmintrin.h"
Push-Location $PSScriptRoot
try {
    $bin = "$PSScriptRoot\shaders\compiled.bin"
    if (-not (Test-Path $bin)) { [IO.File]::WriteAllBytes($bin, (New-Object byte[] 0)) }
    if ($Check) { cargo check --release --message-format short @cargo; exit $LASTEXITCODE }
    if ($Test) { cargo test --release @cargo; exit $LASTEXITCODE }
    cargo build --release @cargo
    $built = if ($Share) { 'target\share\release\oxide.exe' } else { 'target\release\oxide.exe' }
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    # Compile the shaders now and embed them, so the player does not do it on every start.
    $q = Start-Process $built "--compile-shaders ""$bin.new""" -Wait -PassThru -RedirectStandardError target\shaders.log
    if ($q.ExitCode) { 'Compiling shaders failed:'; Get-Content target\shaders.log; exit 1 }
    if ((Get-FileHash "$bin.new").Hash -ne (Get-FileHash $bin).Hash) {
        Move-Item "$bin.new" $bin -Force
        cargo build --release @cargo
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
    } else { Remove-Item "$bin.new" }
    New-Item -ItemType Directory -Force $Out | Out-Null
    # A closed player may still be waiting in the background and would keep its file locked.
    if (Test-Path "$Out\oxide.exe") { Start-Process "$Out\oxide.exe" '--quit' -Wait; Start-Sleep -Milliseconds 400 }
    try { Copy-Item $built $Out -Force -ErrorAction Stop }
    catch { "Close the player first: $Out\oxide.exe is in use"; exit 1 }
    foreach ($n in 'avcodec', 'avformat', 'avfilter', 'avutil', 'swscale', 'swresample') {
        Get-ChildItem "$ff\bin\$n-*.dll" | Where-Object { -not (Test-Path "$Out\$($_.Name)") } | Copy-Item -Destination $Out
    }
    if ($Share) {
        Copy-Item LICENSE, THIRD_PARTY.md $Out
        Copy-Item "$ff\LICENSE.txt" "$Out\FFMPEG-LICENSE.txt"
        $zip = "$Out.zip"
        Remove-Item $zip -ErrorAction SilentlyContinue
        Compress-Archive "$Out\*" $zip
        "Built: $zip"
    }
    "Built: $Out\oxide.exe"
    if ($Run) { & "$Out\oxide.exe" }
} finally { Pop-Location }
