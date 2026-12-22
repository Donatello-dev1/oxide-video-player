# Draws the small sizes of the logo on whole pixels, where the steps are real pixels, and writes the .ico file.
# .\small.ps1 -big FOLDER_WITH_256.png_AND_OTHERS -out rust-video-player.ico
param([string]$big, [string]$out)
Add-Type -AssemblyName System.Drawing
$half = { param($x) 92 * (1 - ($x - 40) / 184) }
function Draw([int]$n) {
    $k = $n / 256.0
    $b = New-Object Drawing.Bitmap $n, $n, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($b)
    $g.Clear([Drawing.Color]::Transparent)
    $fill = New-Object Drawing.Drawing2D.LinearGradientBrush ([Drawing.PointF]::new(40 * $k, 60 * $k)), ([Drawing.PointF]::new(224 * $k, 196 * $k)), ([Drawing.Color]::FromArgb(255, 178, 74)), ([Drawing.Color]::FromArgb(229, 106, 0))
    $blend = New-Object Drawing.Drawing2D.ColorBlend 3
    $blend.Colors = @([Drawing.Color]::FromArgb(255, 178, 74), [Drawing.Color]::FromArgb(255, 136, 0), [Drawing.Color]::FromArgb(229, 106, 0)); $blend.Positions = @(0.0, 0.55, 1.0)
    $fill.InterpolationColors = $blend
    $fill.WrapMode = [Drawing.Drawing2D.WrapMode]::TileFlipXY   # beyond its ends the colour turns back instead of starting over
    # Fewer, bolder steps the smaller it gets, so that each one is still a pixel you can see.
    $steps = if ($n -le 24) { @(26, 26, 20) } elseif ($n -le 48) { @(26, 26, 20, 16) } else { @(26, 26, 20, 16, 12) }
    $mid = $n / 2
    $x = [Math]::Round(40 * $k); $orig = 40.0
    $g.SmoothingMode = 'None'
    foreach ($s in $steps) {
        $w = [Math]::Max(1, [Math]::Round($s * $k))
        $h = [Math]::Max(1, [Math]::Round((& $half ($orig + $s / 2)) * $k))
        $g.FillRectangle($fill, [float]$x, [float]($mid - $h), [float]$w, [float](2 * $h))
        $x += $w; $orig += $s
    }
    # The clean part, smooth, from the last step to the tip.
    $g.SmoothingMode = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'
    $h = (& $half $orig) * $k
    $pts = [Drawing.PointF[]]@([Drawing.PointF]::new($x, $mid - $h), [Drawing.PointF]::new(224 * $k, $mid), [Drawing.PointF]::new($x, $mid + $h))
    $g.FillPolygon($fill, $pts)
    $g.Dispose()
    $b
}
$sizes = 256, 128, 96, 64, 48, 40, 32, 24, 20, 16
$images = foreach ($s in $sizes) {
    $ms = New-Object IO.MemoryStream
    if ($s -le 48) { $bmp = Draw $s; $bmp.Save("$big\$s.png", [Drawing.Imaging.ImageFormat]::Png); $bmp.Save($ms, [Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose() }
    else { $bytes = [IO.File]::ReadAllBytes("$big\$s.png"); $ms.Write($bytes, 0, $bytes.Length) }
    , @($s, $ms.ToArray())
}
# ICONDIR, one ICONDIRENTRY per size, then the PNG images.
$f = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter $f
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$images.Count)
$at = 6 + 16 * $images.Count
foreach ($i in $images) {
    $s = $i[0]; $d = $i[1]
    $w.Write([byte]($s % 256)); $w.Write([byte]($s % 256)); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$d.Length); $w.Write([uint32]$at)
    $at += $d.Length
}
foreach ($i in $images) { $w.Write($i[1]) }
$w.Flush(); [IO.File]::WriteAllBytes($out, $f.ToArray())
"wrote $out with $($images.Count) sizes, $($f.Length) bytes"

