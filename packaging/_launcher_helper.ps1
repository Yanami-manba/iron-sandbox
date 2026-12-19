param(
    [switch]$ForcePick,
    [switch]$EnsureReady,
    [switch]$Prepare,
    [switch]$PresetMenu,
    [string]$Preset = "",
    [switch]$NonInteractiveTest
)

$ErrorActionPreference = "Stop"
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}

$Root = $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($Root)) {
    $Root = Split-Path -Parent $MyInvocation.MyCommand.Path
}
$PathFile = Join-Path $Root "game_path.txt"
$VeraIni  = Join-Path $Root "VERA.INI"

function Test-GameDir([string]$dir) {
    if ([string]::IsNullOrWhiteSpace($dir)) { return $false }
    if (!(Test-Path -LiteralPath $dir -PathType Container)) { return $false }
    return (Test-Path -LiteralPath (Join-Path $dir "gamemd.exe") -PathType Leaf) -or
           ((Test-Path -LiteralPath (Join-Path $dir "ra2.mix") -PathType Leaf) -and (Test-Path -LiteralPath (Join-Path $dir "ra2md.mix") -PathType Leaf))
}

if (-not ("IronSandboxNativePath" -as [type])) {
    try {
        Add-Type -TypeDefinition @"
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;
public static class IronSandboxNativePath {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle CreateFileW(
        string lpFileName, uint dwDesiredAccess, uint dwShareMode,
        IntPtr lpSecurityAttributes, uint dwCreationDisposition,
        uint dwFlagsAndAttributes, IntPtr hTemplateFile);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern uint GetFinalPathNameByHandleW(
        SafeFileHandle hFile, StringBuilder lpszFilePath, uint cchFilePath, uint dwFlags);
    public static string ResolveExistingDir(string path) {
        using (SafeFileHandle h = CreateFileW(path, 0, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero)) {
            if (h.IsInvalid) { return null; }
            StringBuilder sb = new StringBuilder(1024);
            uint len = GetFinalPathNameByHandleW(h, sb, (uint)sb.Capacity, 0);
            if (len == 0) { return null; }
            if (len >= sb.Capacity) {
                sb = new StringBuilder((int)len + 4);
                len = GetFinalPathNameByHandleW(h, sb, (uint)sb.Capacity, 0);
                if (len == 0 || len >= sb.Capacity) { return null; }
            }
            string s = sb.ToString();
            if (s.StartsWith(@"\\?\UNC\", StringComparison.OrdinalIgnoreCase)) {
                return @"\\" + s.Substring(8);
            }
            if (s.StartsWith(@"\\?\", StringComparison.OrdinalIgnoreCase)) {
                return s.Substring(4);
            }
            return s;
        }
    }
}
"@ -ErrorAction SilentlyContinue
    } catch {}
}

function Resolve-PhysicalDirPath([string]$p) {
    $full = [System.IO.Path]::GetFullPath($p).TrimEnd('\', '/')
    if (Test-Path -LiteralPath $full -PathType Container) {
        if ("IronSandboxNativePath" -as [type]) {
            $resolved = [IronSandboxNativePath]::ResolveExistingDir($full)
            if (-not [string]::IsNullOrWhiteSpace($resolved)) {
                return $resolved.TrimEnd('\', '/')
            }
        }
    } else {
        # Walk nearest existing ancestor so nested nonexistent paths under a junction still resolve physically
        $parent = Split-Path -Parent $full
        $leafParts = New-Object System.Collections.Generic.List[string]
        $cur = $full
        while (-not [string]::IsNullOrWhiteSpace($parent) -and ($parent -ne $cur)) {
            $leafParts.Insert(0, (Split-Path -Leaf $cur))
            if (Test-Path -LiteralPath $parent -PathType Container) {
                if ("IronSandboxNativePath" -as [type]) {
                    $resolvedParent = [IronSandboxNativePath]::ResolveExistingDir($parent)
                    if (-not [string]::IsNullOrWhiteSpace($resolvedParent)) {
                        $rebuilt = $resolvedParent.TrimEnd('\', '/')
                        foreach ($seg in $leafParts) { $rebuilt = Join-Path $rebuilt $seg }
                        return $rebuilt.TrimEnd('\', '/')
                    }
                }
                break
            }
            $cur = $parent
            $parent = Split-Path -Parent $cur
        }
    }
    return $full
}

function Test-OverlapsSelfDir([string]$selfDir, [string]$candidateDir) {
    if ([string]::IsNullOrWhiteSpace($selfDir) -or [string]::IsNullOrWhiteSpace($candidateDir)) { return $false }
    try {
        $sFull = Resolve-PhysicalDirPath $selfDir
        $cFull = Resolve-PhysicalDirPath $candidateDir
        if ($sFull.Equals($cFull, [System.StringComparison]::OrdinalIgnoreCase)) { return $true }
        $cPrefix = $cFull + [System.IO.Path]::DirectorySeparatorChar
        $sPrefix = $sFull + [System.IO.Path]::DirectorySeparatorChar
        return $sFull.StartsWith($cPrefix, [System.StringComparison]::OrdinalIgnoreCase) -or
               $cFull.StartsWith($sPrefix, [System.StringComparison]::OrdinalIgnoreCase)
    } catch {
        return $true
    }
}

function Test-MentalOmegaDir([string]$dir) {
    if ([string]::IsNullOrWhiteSpace($dir)) { return $false }
    if (!(Test-Path -LiteralPath $dir -PathType Container)) { return $false }
    if (Test-Path -LiteralPath (Join-Path $dir "rulesmo.ini") -PathType Leaf) { return $true }
    $moMix = @(Get-ChildItem -LiteralPath $dir -Filter "expandmo*.mix" -File -Force -ErrorAction SilentlyContinue)
    return ($moMix.Count -gt 0)
}

function Test-DirHasAnyGameOrModMarker([string]$dir) {
    if ([string]::IsNullOrWhiteSpace($dir)) { return $false }
    if (!(Test-Path -LiteralPath $dir -PathType Container)) { return $false }
    $fixedMarkers = @(
        "ra2.mix",
        "ra2md.mix",
        "gamemd.exe",
        "game.exe",
        "ra2.exe",
        "syringe.exe",
        "ares.dll",
        "phobos.dll",
        "mod.ini"
    )
    foreach ($f in @(Get-ChildItem -LiteralPath $dir -File -Force -ErrorAction SilentlyContinue)) {
        $lower = $f.Name.ToLowerInvariant()
        if ($fixedMarkers -contains $lower) { return $true }
        if ($lower -match '^rules[a-z]{0,2}\.ini$') { return $true }
        if ($lower -match '^expand[a-z]{0,2}[0-9]{2}\.mix$') { return $true }
    }
    return $false
}

function Test-SelfOrAncestorHasGameMarkers([string]$dir) {
    if ([string]::IsNullOrWhiteSpace($dir)) { return $false }
    try {
        $cur = Resolve-PhysicalDirPath $dir
    } catch {
        return $true
    }
    while (-not [string]::IsNullOrWhiteSpace($cur)) {
        if ((Test-GameDir $cur) -or (Test-MentalOmegaDir $cur) -or (Test-DirHasAnyGameOrModMarker $cur)) {
            return $true
        }
        $parent = Split-Path -Parent $cur
        if ([string]::IsNullOrWhiteSpace($parent) -or $parent.Equals($cur, [System.StringComparison]::OrdinalIgnoreCase)) {
            break
        }
        $rootPath = [System.IO.Path]::GetPathRoot($parent)
        if (-not [string]::IsNullOrWhiteSpace($rootPath) -and $parent.Equals($rootPath, [System.StringComparison]::OrdinalIgnoreCase)) {
            $cur = $parent
        } else {
            $cur = $parent.TrimEnd('\', '/')
        }
    }
    return $false
}

function Normalize-SavedDirPath([string]$raw) {
    if ([string]::IsNullOrWhiteSpace($raw)) { return "" }
    $s = $raw.Trim()
    if ($s.Length -ge 2 -and $s.StartsWith('"') -and $s.EndsWith('"')) {
        $s = $s.Substring(1, $s.Length - 2).Trim()
    }
    return $s
}

function Show-ModIsolationNotice([string]$dir) {
    if (Test-MentalOmegaDir $dir) {
        $popupTitle = "【用户须知 / User Notice — IronSandbox】"
        $popupBody = @"
欢迎使用 IronSandbox（钢铁沙盒）！
检测到当前加载目录为《心灵终结》(Mental Omega) 本地目录（仅作物理只读加载，不会修改您原目录中的任何文件）。

在开始游玩前，温馨提示以下几点：
1. IronSandbox 是基于 VERA20K 开源引擎的非官方纯单机衍生分支，并非原版 gamemd.exe / Syringe 引擎，与 Speeder & Mentalmeisters（《心灵终结》官方制作组，https://mentalomega.com）、VERA20K 官方团队及 EA 均无隶属、合作、授权或背书关系。
2. 为避免给原作者团队带来困扰，游玩中如遇到任何闪退、触发器异常、AI 行为或存档问题，请勿向《心灵终结》官方制作组 / 社区或 VERA20K 上游反馈。
3. 欢迎随时在本项目仓库提交反馈或建议：
   https://github.com/Yanami-manba/iron-sandbox/issues

----------------------------------------------------------------------
Welcome to IronSandbox!
A local Mental Omega directory was detected (loaded strictly read-only; zero files in your original directory are modified).

A friendly notice before you play:
1. IronSandbox is an unofficial single-player fork of VERA20K (not original gamemd.exe / Syringe), and is not affiliated with, authorized by, or endorsed by Speeder & Mentalmeisters (https://mentalomega.com), VERA20K official, or Electronic Arts (EA).
2. To avoid troubling the original teams, please do not report crashes, trigger glitches, AI quirks, or save issues encountered here to the Mental Omega team / community or VERA20K upstream.
3. Feel free to report any issues or feedback at our repository:
   https://github.com/Yanami-manba/iron-sandbox/issues
"@
        Write-Host "======================================================================" -ForegroundColor Cyan
        Write-Host " [用户须知 / User Notice — IronSandbox]" -ForegroundColor Cyan
        Write-Host " 已识别本地《心灵终结》(Mental Omega) 目录（物理只读加载，零修改原目录）：" -ForegroundColor Cyan
        Write-Host " 本项目并非原版 gamemd.exe / Syringe，与 VERA20K 官方、EA 及" -ForegroundColor Cyan
        Write-Host " Speeder & Mentalmeisters (https://mentalomega.com) 无隶属或背书关系。" -ForegroundColor Cyan
        Write-Host " 如遇任何问题，请勿向《心灵终结》官方团队或 VERA20K 上游反馈，欢迎至本仓库提交：" -ForegroundColor Cyan
        Write-Host " Unofficial engine fork (NOT gamemd.exe/Syringe). Unaffiliated with &" -ForegroundColor Cyan
        Write-Host " not endorsed by VERA20K, EA, or Speeder & Mentalmeisters (https://mentalomega.com)." -ForegroundColor Cyan
        Write-Host " Please do not report issues from IronSandbox to the MO team or VERA20K upstream." -ForegroundColor Cyan
        Write-Host " Report issues at: https://github.com/Yanami-manba/iron-sandbox/issues" -ForegroundColor Cyan
        Write-Host "======================================================================" -ForegroundColor Cyan

        if ($NonInteractiveTest -or ($env:IRONSANDBOX_HEADLESS_TEST -eq "1")) {
            Write-Host "[MO-USER-NOTICE-TRIGGERED] $popupTitle" -ForegroundColor Cyan
            Write-Host $popupBody -ForegroundColor Cyan
        } else {
            try {
                Add-Type -AssemblyName System.Windows.Forms
                $noticeForm = $null
                try {
                    $noticeForm = New-Object System.Windows.Forms.Form
                    $noticeForm.TopMost = $true
                    $noticeForm.ShowInTaskbar = $false
                    $noticeForm.StartPosition = [System.Windows.Forms.FormStartPosition]::CenterScreen
                    [void][System.Windows.Forms.MessageBox]::Show(
                        $noticeForm,
                        $popupBody,
                        $popupTitle,
                        [System.Windows.Forms.MessageBoxButtons]::OK,
                        [System.Windows.Forms.MessageBoxIcon]::Information,
                        [System.Windows.Forms.MessageBoxDefaultButton]::Button1
                    )
                } finally {
                    if ($null -ne $noticeForm) { $noticeForm.Dispose() }
                }
            } catch {
                # 图形弹窗不可用时已于终端输出中英双语用户须知，不强制阻断启动。
            }
        }
    }
}

function Read-IniFileLines([string]$file) {
    $bytes = [System.IO.File]::ReadAllBytes($file)
    if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) {
        $text = [System.Text.Encoding]::UTF8.GetString($bytes, 3, $bytes.Length - 3)
    } else {
        $utf8Strict = [System.Text.UTF8Encoding]::new($false, $true)
        try {
            $text = $utf8Strict.GetString($bytes)
        } catch {
            $text = [System.Text.Encoding]::Default.GetString($bytes)
        }
    }
    $list = [System.Collections.Generic.List[string]]::new()
    if ($text.Length -gt 0) {
        foreach ($l in ($text -split "\r?\n")) {
            $list.Add($l)
        }
        if ($list.Count -gt 0 -and $list[$list.Count - 1] -eq "" -and $text.EndsWith("`n")) {
            $list.RemoveAt($list.Count - 1)
        }
    }
    return ,$list
}

function Ensure-VeraIni([string]$file) {
    if (-not (Test-Path -LiteralPath $file)) {
        $defaultIni = @(
            "; ====================================================================",
            "; IronSandbox（钢铁沙盒）v1.1.0 — 干净出厂默认配置 (VERA.INI)",
            "; 基于 GPLv3 开源项目 VERA20K 的非官方单机沙盒分支",
            "; ====================================================================",
            "[Paths]",
            "GameDir=",
            "ImportSettings=no",
            "",
            "[Video]",
            "ScreenWidth=1600",
            "ScreenHeight=900",
            "StretchMovies=no",
            "",
            "[VERA]",
            "FullScreen=no",
            "OriginalShape=no",
            "WideMainMenu=yes",
            "SkipIntro=yes",
            "MouseWheelZoom=yes",
            "RenderInterpolation=yes",
            "HighRefreshRateInBattle=yes",
            "MassBattleFastRender=yes",
            "ExperimentalMaster=yes",
            "LeftSupportPowerBar=yes",
            "TranslucentFog=yes",
            "HighTerrainBuildingLift=no",
            "PauseOnFocusLoss=no",
            "SkirmishCheats=yes",
            "PlayerName=Commander",
            "Sidebar=100",
            "SidebarColumns=2",
            "Ares=Auto",
            "Kratos=Auto",
            "NPatch=Auto",
            "Phobos=Off",
            "VSync=yes",
            "HdMapPreviews=yes",
            "LeftSupportPowerLayout=split",
            "LeftSupportPowerScale=75",
            "LeftSupportPowerNumbers=no",
            "BuildPerimeter=1",
            "Font=Classic",
            "VeraIcon=yes",
            "",
            "[Intro]",
            "Play=no"
        )
        [System.IO.File]::WriteAllLines($file, $defaultIni, [System.Text.UTF8Encoding]::new($false))
    }
}

function Format-IniValue([string]$value) {
    if ($null -eq $value) { return "" }
    if ($value.IndexOfAny([char[]]@("`r", "`n", [char]0)) -ge 0) {
        throw "Invalid line break or NUL in INI setting"
    }
    if ($value.Contains(';') -or $value.StartsWith('"') -or ($value.Trim() -ne $value)) {
        return '"' + $value + '"'
    }
    return $value
}

function Parse-IniValue([string]$raw) {
    if ($null -eq $raw) { return "" }
    $trimmed = $raw.Trim(" `t`r`n".ToCharArray())
    if ($trimmed.StartsWith('"')) {
        $afterOpen = $trimmed.Substring(1)
        $closeQuote = $afterOpen.IndexOf('"')
        if ($closeQuote -lt 0) {
            return ""
        }
        return $afterOpen.Substring(0, $closeQuote)
    }
    $semi = $trimmed.IndexOf(';')
    if ($semi -ge 0) {
        $trimmed = $trimmed.Substring(0, $semi)
    }
    return $trimmed.TrimEnd(" `t`r`n".ToCharArray())
}

function Get-IniKey([string]$file, [string]$section, [string]$key) {
    if (-not (Test-Path -LiteralPath $file)) { return "" }
    $lines = Read-IniFileLines $file
    $secHeader = "[$section]"
    $inSec = $false
    foreach ($l in $lines) {
        $t = $l.Trim()
        if ($t.Length -eq 0 -or $t.StartsWith(';') -or $t.StartsWith('#')) {
            continue
        }
        if ($t -match '^\[.*\]$') {
            $inSec = $t.Equals($secHeader, [System.StringComparison]::OrdinalIgnoreCase)
            continue
        }
        if ($inSec -and $l -match "^\s*$([regex]::Escape($key))\s*=(.*)$") {
            return (Parse-IniValue $Matches[1])
        }
    }
    return ""
}

function Update-IniKey([string]$file, [string]$section, [string]$key, [string]$value) {
    $formatted = Format-IniValue $value
    Ensure-VeraIni $file
    $lines = Read-IniFileLines $file
    $secHeader = "[$section]"
    $secStart = -1
    $secEnd = $lines.Count
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $t = $lines[$i].Trim()
        if ($t -match '^\[.*\]$') {
            if ($secStart -ge 0) {
                $secEnd = $i
                break
            }
            if ($t.Equals($secHeader, [System.StringComparison]::OrdinalIgnoreCase)) {
                $secStart = $i
            }
        }
    }
    if ($secStart -lt 0) {
        if ($lines.Count -gt 0 -and $lines[$lines.Count - 1].Trim() -ne "") {
            $lines.Add("")
        }
        $lines.Add($secHeader)
        $lines.Add("$key=$formatted")
    } else {
        $replaced = $false
        $dupIndices = New-Object System.Collections.Generic.List[int]
        for ($i = $secStart + 1; $i -lt $secEnd; $i++) {
            $lt = $lines[$i].TrimStart()
            if ($lt.StartsWith(';') -or $lt.StartsWith('#')) {
                continue
            }
            if ($lines[$i] -match "^\s*$([regex]::Escape($key))\s*=") {
                if (-not $replaced) {
                    $lines[$i] = "$key=$formatted"
                    $replaced = $true
                } else {
                    $dupIndices.Add($i)
                }
            }
        }
        for ($d = $dupIndices.Count - 1; $d -ge 0; $d--) {
            $lines.RemoveAt($dupIndices[$d])
        }
        if (-not $replaced) {
            $insertPos = $secEnd
            while ($insertPos -gt ($secStart + 1) -and [string]::IsNullOrWhiteSpace($lines[$insertPos - 1])) {
                $insertPos--
            }
            $lines.Insert($insertPos, "$key=$formatted")
        }
    }
    [System.IO.File]::WriteAllLines($file, $lines.ToArray(), [System.Text.UTF8Encoding]::new($false))
}

function Apply-Preset([string]$p) {
    switch ($p) {
        "900p" {
            Update-IniKey $VeraIni "Video" "ScreenWidth" "1600"
            Update-IniKey $VeraIni "Video" "ScreenHeight" "900"
            Update-IniKey $VeraIni "VERA" "FullScreen" "no"
            Update-IniKey $VeraIni "VERA" "RenderInterpolation" "yes"
            Update-IniKey $VeraIni "VERA" "HighRefreshRateInBattle" "yes"
            Update-IniKey $VeraIni "VERA" "MassBattleFastRender" "yes"
            Update-IniKey $VeraIni "VERA" "TranslucentFog" "yes"
            Write-Host "[OK] 已切换为 1600x900 窗口模式（推荐 16:9）" -ForegroundColor Green
        }
        "720p" {
            Update-IniKey $VeraIni "Video" "ScreenWidth" "1280"
            Update-IniKey $VeraIni "Video" "ScreenHeight" "720"
            Update-IniKey $VeraIni "VERA" "FullScreen" "no"
            Update-IniKey $VeraIni "VERA" "RenderInterpolation" "yes"
            Update-IniKey $VeraIni "VERA" "HighRefreshRateInBattle" "yes"
            Update-IniKey $VeraIni "VERA" "MassBattleFastRender" "yes"
            Update-IniKey $VeraIni "VERA" "TranslucentFog" "yes"
            Write-Host "[OK] 已切换为 1280x720 窗口模式（轻薄本/核显推荐）" -ForegroundColor Green
        }
        "1080p" {
            Update-IniKey $VeraIni "Video" "ScreenWidth" "1920"
            Update-IniKey $VeraIni "Video" "ScreenHeight" "1080"
            Update-IniKey $VeraIni "VERA" "FullScreen" "no"
            Update-IniKey $VeraIni "VERA" "RenderInterpolation" "yes"
            Update-IniKey $VeraIni "VERA" "HighRefreshRateInBattle" "yes"
            Update-IniKey $VeraIni "VERA" "MassBattleFastRender" "yes"
            Update-IniKey $VeraIni "VERA" "TranslucentFog" "yes"
            Write-Host "[OK] 已切换为 1920x1080 高清窗口模式（独显推荐）" -ForegroundColor Green
        }
        "igpu" {
            Update-IniKey $VeraIni "Video" "ScreenWidth" "1280"
            Update-IniKey $VeraIni "Video" "ScreenHeight" "720"
            Update-IniKey $VeraIni "VERA" "FullScreen" "no"
            Update-IniKey $VeraIni "VERA" "RenderInterpolation" "no"
            Update-IniKey $VeraIni "VERA" "HighRefreshRateInBattle" "no"
            Update-IniKey $VeraIni "VERA" "MassBattleFastRender" "yes"
            Update-IniKey $VeraIni "VERA" "TranslucentFog" "no"
            Write-Host "[OK] 已切换为 核显省电兼容模式（1280x720 + 关闭高耗特效）" -ForegroundColor Green
        }
        default {
            Write-Host "[提示] 未识别的预设选项: $p" -ForegroundColor Yellow
            exit 3
        }
    }
}

# Hard guard BEFORE any preset write, VERA.INI creation, or mod-start.txt cleanup:
# refuse immediately if IronSandbox was dropped inside (or nested under) a retail game or Mod installation directory!
if (Test-SelfOrAncestorHasGameMarkers $Root) {
    Write-Host "[错误] 检测到钢铁沙盒被直接放置在本地游戏/Mod 目录或其子目录内部: $Root" -ForegroundColor Red
    Write-Host "       请将钢铁沙盒移动至游戏目录之外的独立新建文件夹运行，确保仅只读访问本地游戏目录、不修改原目录文件。" -ForegroundColor Yellow
    exit 6
}
$ModStartFile = Join-Path $Root "mod-start.txt"
if ((-not $PresetMenu) -and ($Preset -eq "") -and (Test-Path -LiteralPath $ModStartFile -PathType Leaf)) {
    Remove-Item -LiteralPath $ModStartFile -Force -ErrorAction SilentlyContinue
}

if ($PresetMenu) {
    Write-Host "============================================================" -ForegroundColor Cyan
    Write-Host "  IronSandbox（钢铁沙盒）v1.1.0 — 画质与核显兼容模式切换" -ForegroundColor Cyan
    Write-Host "============================================================" -ForegroundColor Cyan
    Write-Host "  [1] 1600x900 窗口模式 (推荐 16:9)"
    Write-Host "  [2] 1280x720 窗口模式 (轻薄本推荐)"
    Write-Host "  [3] 1920x1080 高清窗口模式 (独显推荐)"
    Write-Host "  [4] 核显/集显省电兼容模式 (720p + 关闭插值与高耗特效)"
    Write-Host ""
    $choice = (Read-Host "请输入数字 1-4 并回车").Trim()
    switch ($choice) {
        "1" { Apply-Preset "900p" }
        "2" { Apply-Preset "720p" }
        "3" { Apply-Preset "1080p" }
        "4" { Apply-Preset "igpu" }
        default { Write-Host "[已取消] 未做修改。" -ForegroundColor Yellow }
    }
    exit 0
}

if ($Preset -ne "") {
    Apply-Preset $Preset
    exit 0
}

$GameDir = ""
$saved = ""
if (-not $ForcePick) {
    if (Test-Path -LiteralPath $PathFile) {
        $savedBytes = [System.IO.File]::ReadAllBytes($PathFile)
        $offset = 0
        if ($savedBytes.Length -ge 3 -and $savedBytes[0] -eq 0xEF -and $savedBytes[1] -eq 0xBB -and $savedBytes[2] -eq 0xBF) {
            $offset = 3
        }
        $utf8Strict = [System.Text.UTF8Encoding]::new($false, $true)
        try {
            $saved = Normalize-SavedDirPath ($utf8Strict.GetString($savedBytes, $offset, $savedBytes.Length - $offset))
        } catch {
            try {
                $cp936 = [System.Text.Encoding]::GetEncoding(936)
                $saved = Normalize-SavedDirPath ($cp936.GetString($savedBytes, $offset, $savedBytes.Length - $offset))
            } catch {
                $saved = Normalize-SavedDirPath ([System.Text.Encoding]::Default.GetString($savedBytes, $offset, $savedBytes.Length - $offset))
            }
        }
        if ((Test-GameDir $saved) -and (-not (Test-OverlapsSelfDir $Root $saved))) {
            $GameDir = $saved
        } elseif (-not [string]::IsNullOrWhiteSpace($saved)) {
            if (Test-OverlapsSelfDir $Root $saved) {
                Write-Host "[提示] 先前记录的游戏目录与钢铁沙盒自身目录重叠（须独立分开放置以保持游戏目录零修改）: $saved" -ForegroundColor Yellow
            } else {
                Write-Host "[提示] 先前记录的游戏目录已失效或缺少核心资源文件: $saved" -ForegroundColor Yellow
            }
        }
    }
    if ([string]::IsNullOrWhiteSpace($GameDir)) {
        $iniDir = Normalize-SavedDirPath (Get-IniKey $VeraIni "Paths" "GameDir")
        if ((Test-GameDir $iniDir) -and (-not (Test-OverlapsSelfDir $Root $iniDir))) {
            $GameDir = $iniDir
        }
    }
    # Fast silent path when already configured and valid (confirm MO warning BEFORE persisting any config/cache write)
    if (-not [string]::IsNullOrWhiteSpace($GameDir)) {
        Show-ModIsolationNotice $GameDir
        Ensure-VeraIni $VeraIni
        if ((Get-IniKey $VeraIni "Paths" "GameDir") -ne $GameDir) {
            Update-IniKey $VeraIni "Paths" "GameDir" $GameDir
        }
        if ((-not (Test-Path -LiteralPath $PathFile)) -or ($saved -ne $GameDir)) {
            [System.IO.File]::WriteAllText($PathFile, $GameDir, [System.Text.UTF8Encoding]::new($false))
        }
        exit 0
    }
}

Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  IronSandbox（钢铁沙盒）v1.1.0 — VERA20K 非官方单机沙盒分支" -ForegroundColor Cyan
Write-Host "  基于 GPLv3 开源项目 VERA20K 二次开发 · 免费开源 · 零内置游戏资产" -ForegroundColor Gray
Write-Host "============================================================" -ForegroundColor Cyan

if ([string]::IsNullOrWhiteSpace($GameDir)) {
    if ($NonInteractiveTest) {
        Write-Host "[TEST-NEEDS-PICK] 未检测到有效本地游戏目录，需进入目录选择交互流程。" -ForegroundColor Yellow
        exit 5
    }
    Write-Host ""
    Write-Host "请在弹出的窗口中选择本机合法持有的原版《红色警戒 2：尤里的复仇》或兼容 Ares / Phobos 规范的本地根目录（只读加载，含 ra2.mix + ra2md.mix 或 gamemd.exe）..." -ForegroundColor Yellow
    $selected = ""
    try {
        Add-Type -AssemblyName System.Windows.Forms
        $dlg = New-Object System.Windows.Forms.FolderBrowserDialog
        $dlg.Description = "请选择本机合法持有的原版《红色警戒 2：尤里的复仇》或兼容 Ares / Phobos 规范的本地根目录（只读加载，含 ra2.mix + ra2md.mix 或 gamemd.exe）"
        $dlg.ShowNewFolderButton = $false
        $topForm = $null
        try {
            $topForm = New-Object System.Windows.Forms.Form
            $topForm.TopMost = $true
            $topForm.ShowInTaskbar = $false
            $res = $dlg.ShowDialog($topForm)
        } finally {
            if ($null -ne $topForm) { $topForm.Dispose() }
        }
        if ($res -eq [System.Windows.Forms.DialogResult]::OK) {
            $selected = $dlg.SelectedPath
        }
    } catch {
        Write-Host "[提示] 图形目录选择框不可用，请直接在下方输入本地游戏根目录完整路径：" -ForegroundColor Yellow
        $selected = (Read-Host "本地游戏根目录路径").Trim().Trim('"')
    }
    if ([string]::IsNullOrWhiteSpace($selected)) {
        Write-Host "[已取消] 未选择游戏目录，请重新双击启动。" -ForegroundColor Red
        exit 2
    }
    if (Test-OverlapsSelfDir $Root $selected) {
        Write-Host "[错误] 请勿将钢铁沙盒放在本地游戏目录内部，或将钢铁沙盒自身目录选为游戏目录: $selected" -ForegroundColor Red
        Write-Host "       请将钢铁沙盒独立放置在游戏目录之外的单独文件夹，确保仅只读访问本地游戏目录、不修改原目录文件。" -ForegroundColor Yellow
        exit 6
    }
    if (-not (Test-GameDir $selected)) {
        Write-Host "[错误] 所选目录中未找到 gamemd.exe 或 ra2.mix + ra2md.mix: $selected" -ForegroundColor Red
        Write-Host "       请重新运行并选择正确的本地游戏根目录。" -ForegroundColor Yellow
        exit 4
    }
    $GameDir = $selected
}

Show-ModIsolationNotice $GameDir
[System.IO.File]::WriteAllText($PathFile, $GameDir, [System.Text.UTF8Encoding]::new($false))
Update-IniKey $VeraIni "Paths" "GameDir" $GameDir
Write-Host "[就绪] 游戏目录已配置为（只读加载）: $GameDir" -ForegroundColor Green
exit 0
