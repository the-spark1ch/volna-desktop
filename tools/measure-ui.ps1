# Run from PowerShell 7. Build a disposable test copy so the normal EXE stays untouched.
param([string]$Source = (Split-Path $PSScriptRoot), [ValidateRange(1,10)][int]$Runs = 1)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$dir = Join-Path $root "target/ui-bench-$([guid]::NewGuid().ToString('N').Substring(0,8))"
New-Item -ItemType Directory -Path $dir | Out-Null
Copy-Item -LiteralPath "$Source/src","$Source/assets","$Source/Cargo.toml","$Source/Cargo.lock","$Source/build.rs" -Destination $dir -Recurse
$js = Get-Content "$dir/assets/app.js" -Raw
$fixture = Get-Content "$PSScriptRoot/ui-workload.js" -Raw
if (!$js.Contains("  ipc('app_ready');") -or !$js.Contains('    if (window.ipc &&')) {throw 'Unexpected UI entry point'}
$js = $js.Replace("  ipc('app_ready');", $fixture).Replace('    if (window.ipc &&', '    if (!["measure","win_close","win_quit"].includes(type)) return; if (window.ipc &&')
Set-Content "$dir/assets/app.js" -Value $js -Encoding utf8
$instrument = '        "measure" => std::fs::write(std::path::PathBuf::from(std::env::var("APPDATA").unwrap()).join("phase.json"), body).unwrap(),'
(Get-Content "$dir/src/main.rs" -Raw).Replace('        "app_ready" => {', $instrument + [Environment]::NewLine + '        "app_ready" => {') | Set-Content "$dir/src/main.rs" -Encoding utf8
foreach ($file in 'Cargo.toml','Cargo.lock') {
    (Get-Content "$dir/$file" -Raw).Replace('name = "volna"','name = "benchvolna"') | Set-Content "$dir/$file" -Encoding utf8
}
cargo build --manifest-path "$dir/Cargo.toml" --target-dir "$root/target" --locked --release
if ($LASTEXITCODE) {throw 'Build failed'}
Copy-Item "$root/target/release/benchvolna.exe" "$dir/benchvolna.exe"
$oldAppData = $env:APPDATA
$oldLocal = $env:LOCALAPPDATA
try {
    $env:APPDATA = $dir
    $env:LOCALAPPDATA = $dir
    foreach ($run in 1..$Runs) {
        if ($run -gt 1) {Start-Sleep -Seconds 2}
        if (Get-Process -Name volna,benchvolna -ErrorAction SilentlyContinue) {throw 'Close Volna before measuring'}
        $marker = "$dir/phase.json"
        if (Test-Path $marker) {Remove-Item -LiteralPath $marker}
        $proc = Start-Process -WindowStyle Hidden -FilePath "$dir/benchvolna.exe" -PassThru
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $phase = ''
        try {
            while (!$proc.HasExited) {
                if ($timer.Elapsed.TotalSeconds -gt 70) {throw 'Benchmark timeout'}
                Start-Sleep -Milliseconds 100
                if (!(Test-Path $marker)) {continue}
                try {$sample = Get-Content $marker -Raw | ConvertFrom-Json} catch {continue}
                if (!$sample -or $sample.phase -eq $phase) {continue}
                $phase = $sample.phase
                if ($phase -eq 'error') {throw $sample.message}
                $all = Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -Property ParentProcessId,ProcessId
                $ids = @($proc.Id)
                do {
                    $children = @($all | Where-Object {$_.ParentProcessId -in $ids -and $_.ProcessId -notin $ids} | Select-Object -ExpandProperty ProcessId)
                    $ids += $children
                } while ($children.Count)
                $tree = Get-Process -Id $ids -ErrorAction SilentlyContinue
                $proc.Refresh()
                [pscustomobject]@{
                    run = $run
                    phase = $phase
                    processes = $tree.Count
                    privateMiB = [math]::Round(($tree | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB, 2)
                    nativeMiB = [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
                    cpuSeconds = [math]::Round(($tree | Measure-Object CPU -Sum).Sum, 3)
                    rows = $sample.rows
                    queue = $sample.queue
                    index = $sample.index
                    elapsedMs = $sample.elapsed
                }
            }
            if ($phase -ne 'tray') {throw 'Incomplete benchmark'}
        } finally {
            if (!$proc.HasExited) {$proc.Kill()}
            $proc.Dispose()
        }
    }
} finally {
    $env:APPDATA = $oldAppData
    $env:LOCALAPPDATA = $oldLocal
}
