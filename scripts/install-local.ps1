param(
    [switch]$SkipBuild,
    [switch]$Launch
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$InstallDir = Join-Path $env:LOCALAPPDATA "Json2docx\bin"

if (-not $SkipBuild) {
    Write-Host "[1/3] 构建前端 dist..."
    pnpm --dir (Join-Path $RepoRoot "apps\desktop") build
    if ($LASTEXITCODE -ne 0) { throw "前端构建失败" }

    Write-Host "[2/3] 编译 Release 版 json2docx-desktop 与 json2docx-mcp..."
    cargo build --release --manifest-path (Join-Path $RepoRoot "apps\desktop\src-tauri\Cargo.toml")
    if ($LASTEXITCODE -ne 0) { throw "桌面端编译失败" }

    cargo build --release --manifest-path (Join-Path $RepoRoot "Cargo.toml") --bin json2docx-mcp
    if ($LASTEXITCODE -ne 0) { throw "json2docx-mcp 编译失败" }
}

Write-Host "[3/3] 部署可执行文件到标准用户目录: $InstallDir"
Stop-Process -Name "json2docx-desktop" -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null

$DesktopSrc = Join-Path $RepoRoot "apps\desktop\src-tauri\target\release\json2docx-desktop.exe"
$McpSrc = Join-Path $RepoRoot "target\release\json2docx-mcp.exe"
$DesktopDst = Join-Path $InstallDir "json2docx-desktop.exe"
$McpDst = Join-Path $InstallDir "json2docx-mcp.exe"

# 先删除旧文件再复制，确保新文件完全继承目标目录的中完整性 ACL 而非源目录低完整性标签
Remove-Item $DesktopDst, $McpDst -Force -ErrorAction SilentlyContinue
Copy-Item -Path $DesktopSrc -Destination $DesktopDst -Force
Copy-Item -Path $McpSrc -Destination $McpDst -Force

$ShortcutPath = Join-Path ([Environment]::GetFolderPath("Desktop")) "Json2docx 工作台.lnk"
$Wsh = New-Object -ComObject WScript.Shell
$Shortcut = $Wsh.CreateShortcut($ShortcutPath)
$Shortcut.TargetPath = $DesktopDst
$Shortcut.WorkingDirectory = $RepoRoot
$Shortcut.IconLocation = "$DesktopDst,0"
$Shortcut.Description = "Json2docx 本地文档工作台"
$Shortcut.Save()

Write-Host "已部署:"
Write-Host "  桌面端  : $DesktopDst"
Write-Host "  MCP     : $McpDst"
Write-Host "  快捷方式: $ShortcutPath"

if ($Launch) {
    Start-Process -FilePath $DesktopDst
    Write-Host "已启动 Json2docx。"
}
