[CmdletBinding()]
param(
    [string]$ProcessName = "izumi-talk",
    [int]$Cycles = 10,
    [int]$PauseBetweenCyclesSec = 2,
    [switch]$IncludeWebView2,
    [switch]$NonInteractive,
    [string]$OutJson = "",
    [int64]$MaxSystemRamMb = 28672
)

$ErrorActionPreference = "Stop"

if ($Cycles -lt 10) {
    throw "RT-08 requires at least 10 character-switch cycles (got $Cycles)."
}

$NormalizedName = $ProcessName -replace '\.exe$', ''
$MaxCycleGrowthBytes = 50 * 1024 * 1024

function Get-DescendantWebView2Pids {
    param([int[]]$RootPids)

    $allProcs = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name
    $childrenByParent = @{}
    foreach ($p in $allProcs) {
        $ppid = [int]$p.ParentProcessId
        if (-not $childrenByParent.ContainsKey($ppid)) {
            $childrenByParent[$ppid] = [System.Collections.Generic.List[int]]::new()
        }
        $childrenByParent[$ppid].Add([int]$p.ProcessId)
    }

    $visited = [System.Collections.Generic.HashSet[int]]::new()
    $queue = [System.Collections.Generic.Queue[int]]::new()
    foreach ($r in $RootPids) {
        if ($visited.Add($r)) {
            $queue.Enqueue($r)
        }
    }

    $wvPids = [System.Collections.Generic.List[int]]::new()
    $wvNames = @("msedgewebview2.exe", "msedgewebview2")
    $byPid = @{}
    foreach ($p in $allProcs) {
        $byPid[[int]$p.ProcessId] = $p.Name
    }

    while ($queue.Count -gt 0) {
        $cur = $queue.Dequeue()
        if ($childrenByParent.ContainsKey($cur)) {
            foreach ($child in $childrenByParent[$cur]) {
                if ($visited.Add($child)) {
                    $queue.Enqueue($child)
                    $cname = $byPid[$child]
                    if ($cname -and ($wvNames -contains $cname.ToLowerInvariant())) {
                        $wvPids.Add($child)
                    }
                }
            }
        }
    }
    return $wvPids
}

function Get-TargetWorkingSetBytes {
    param([string]$Name, [bool]$WithWebView2)

    $procs = Get-Process -Name $Name -ErrorAction SilentlyContinue
    if (-not $procs) {
        throw "Process '$Name' not found. Start IZUMI_TALK_RUST before running RT-08."
    }
    $total = [int64](($procs | Measure-Object -Property WorkingSet64 -Sum).Sum)
    if ($WithWebView2) {
        $rootPids = @($procs | ForEach-Object { [int]$_.Id })
        $wvPids = Get-DescendantWebView2Pids -RootPids $rootPids
        if ($wvPids.Count -gt 0) {
            $wvProcs = Get-Process -Id $wvPids -ErrorAction SilentlyContinue
            if ($wvProcs) {
                $total += [int64](($wvProcs | Measure-Object -Property WorkingSet64 -Sum).Sum)
            }
        }
    }
    return $total
}

function Get-UsedSystemRamMb {
    $os = Get-CimInstance Win32_OperatingSystem
    $usedKb = [int64]$os.TotalVisibleMemorySize - [int64]$os.FreePhysicalMemory
    return [int64][Math]::Ceiling($usedKb / 1024.0)
}

if ($OutJson -ne "") {
    $parentDir = Split-Path -Path $OutJson -Parent
    if ($parentDir -and -not (Test-Path -Path $parentDir)) {
        New-Item -ItemType Directory -Path $parentDir -Force | Out-Null
    }
}

$characters = @("Izumi", "Hana", "Fumi")
$records = @()

Write-Host "RT-08 10-cycle RAM audit for '$NormalizedName' (IncludeWebView2=$IncludeWebView2)"
for ($i = 1; $i -le $Cycles; $i++) {
    $char = $characters[($i - 1) % $characters.Count]
    if ($NonInteractive) {
        Write-Host "Cycle $i/$Cycles -> [$char], waiting ${PauseBetweenCyclesSec}s..."
        Start-Sleep -Seconds $PauseBetweenCyclesSec
    } else {
        Read-Host "Cycle $i/$Cycles -> Switch active model to [$char] in UI, then press Enter" | Out-Null
    }

    $wsBytes = Get-TargetWorkingSetBytes -Name $NormalizedName -WithWebView2 $IncludeWebView2.IsPresent
    $sysRamMb = Get-UsedSystemRamMb
    $records += [PSCustomObject]@{
        cycle               = $i
        character           = $char
        working_set_bytes   = $wsBytes
        working_set_mb      = [Math]::Round($wsBytes / 1MB, 2)
        system_ram_used_mb  = $sysRamMb
    }
}

$records | Format-Table -AutoSize

$cycle2Bytes = [int64]$records[1].working_set_bytes
$peakAfterCycle2 = [int64](($records | Select-Object -Skip 2 | Measure-Object -Property working_set_bytes -Maximum).Maximum)
$growthBytes = [Math]::Max(0, $peakAfterCycle2 - $cycle2Bytes)
$peakSysRamMb = [int64](($records | Measure-Object -Property system_ram_used_mb -Maximum).Maximum)

$passed = ($growthBytes -lt $MaxCycleGrowthBytes) -and ($peakSysRamMb -le $MaxSystemRamMb)
$summary = [PSCustomObject]@{
    passed               = $passed
    cycle2_bytes         = $cycle2Bytes
    peak_after_c2_bytes  = $peakAfterCycle2
    growth_bytes         = $growthBytes
    growth_mb            = [Math]::Round($growthBytes / 1MB, 2)
    max_growth_mb        = 50
    peak_system_ram_mb   = $peakSysRamMb
    max_system_ram_mb    = $MaxSystemRamMb
    cycles               = $records
}

if ($OutJson -ne "") {
    $summary | ConvertTo-Json -Depth 4 | Set-Content -Path $OutJson -Encoding UTF8
    Write-Host "Saved RT-08 report to $OutJson"
}

Write-Host ("Growth (cycle 2 -> peak 3..{0}): {1} MB (< 50 MB) | Peak System RAM: {2} MB (<= {3} MB)" -f `
    $Cycles, $summary.growth_mb, $peakSysRamMb, $MaxSystemRamMb)

if (-not $passed) {
    [Console]::Error.WriteLine("RT-08 FAILED")
    exit 1
}

Write-Host "RT-08 PASSED"
exit 0
