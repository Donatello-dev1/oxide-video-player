# Builds the player and puts a ready-to-run copy in .\dist
# -Share builds a copy to give away: no folder of this computer is written into rust-video-player.exe, and the folder becomes a zip.
param([switch]$Check, [switch]$Run, [switch]$Test, [switch]$Share, [string]$Out = "dist")
$tools = "$env:USERPROFILE\Tools"
$cargo = @()
if ($Share) {
    # The last prefix that matches wins, so the home folder comes first.
    $map = [ordered]@{ "$env:USERPROFILE" = '/home'; "$env:USERPROFILE\.cargo\registry\src" = '/cargo'; "$env:USERPROFILE\.rustup" = '/rustup'; $tools = '/tools'; "$PSScriptRoot" = '/rust-video-player' }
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
    $built = if ($Share) { 'target\share\release\rust-video-player.exe' } else { 'target\release\rust-video-player.exe' }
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
    foreach ($old in "$Out\rust-video-player.exe", "$Out\lib\rust-video-player.exe") { if (Test-Path $old) { Start-Process $old '--quit' -Wait; Start-Sleep -Milliseconds 400 } }
    # A copy to give away shows one file, "Rust Video Player.exe", which starts lib\rust-video-player.exe: the player has to sit beside
    # the FFmpeg libraries, which Windows loads before the player runs.
    $lib = if ($Share) { "$Out\lib" } else { $Out }
    New-Item -ItemType Directory -Force $lib | Out-Null
    try { Copy-Item $built $lib -Force -ErrorAction Stop }
    catch { "Close the player first: $lib\rust-video-player.exe is in use"; exit 1 }
    if ($Share) { Copy-Item ($built -replace 'rust-video-player\.exe$', 'launch.exe') "$Out\Rust Video Player.exe" -Force }
    foreach ($n in 'avcodec', 'avformat', 'avfilter', 'avutil', 'swscale', 'swresample') {
        Get-ChildItem "$ff\bin\$n-*.dll" | Where-Object { -not (Test-Path "$lib\$($_.Name)") } | Copy-Item -Destination $lib
    }
    if ($Share) {
        Copy-Item LICENSE, THIRD_PARTY.md $lib
        Copy-Item "$ff\LICENSE.txt" "$lib\FFMPEG-LICENSE.txt"
        $zip = "$Out.zip"
        Remove-Item $zip -ErrorAction SilentlyContinue
        Compress-Archive "$Out\*" $zip
        "Built: $zip"
        # The same ready player at the top of the project, for whoever downloads the project itself.
        if ((Resolve-Path $Out).Path -ne $PSScriptRoot) {
            Copy-Item "$Out\Rust Video Player.exe" $PSScriptRoot -Force
            Copy-Item "$Out\lib" $PSScriptRoot -Recurse -Force
        }
    }
    "Built: $lib\rust-video-player.exe"
    if ($Run) { & "$lib\rust-video-player.exe" }
} finally { Pop-Location }
