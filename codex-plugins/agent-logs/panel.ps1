param([ValidateSet('mcp','panel')] [string] $Mode = 'panel')
$ErrorActionPreference = 'Stop'
$version = '0.8.2'
$binary = Join-Path $PSScriptRoot 'codex-logs-collector.exe'
if (-not (Test-Path -LiteralPath $binary)) {
    $dir = Join-Path $env:LOCALAPPDATA "1flowbase\agent-logs\$version"
    $binary = Join-Path $dir 'codex-logs-collector.exe'
    if (-not (Test-Path -LiteralPath $binary)) {
        $hash = (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'release.sha256') -Raw).Trim()
        if ($hash -notmatch '^[a-f0-9]{64}$') { throw 'No verified collector release' }
        $arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant().Replace('x64','amd64')
        if ($arch -notin 'amd64','arm64') { throw 'Unsupported platform' }
        $temp = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString()))
        try {
            $archive = Join-Path $temp.FullName 'distribution.tar.gz'
            $url = "https://github.com/taichuy/1flowbase-official-plugins/releases/download/codex-logs-collector-v$version/codex-logs-collector-$version-distribution.tar.gz"
            Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $archive
            if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $hash) { throw 'Invalid release checksum' }
            $zip = "codex-logs-collector-$version-windows-$arch.zip"
            tar.exe -xzf $archive -C $temp.FullName $zip
            if ($LASTEXITCODE) { throw 'Cannot extract collector' }
            Expand-Archive -LiteralPath (Join-Path $temp.FullName $zip) -DestinationPath $temp.FullName -Force
            New-Item -ItemType Directory -Force -Path $dir | Out-Null
            Move-Item -LiteralPath (Join-Path $temp.FullName 'codex-logs-collector.exe') -Destination $binary
        } finally {
            if ($temp.FullName -eq [IO.Path]::Combine([IO.Path]::GetTempPath(),$temp.Name) -and $temp.Name -match '^[0-9a-f-]{36}$') {
                Remove-Item -LiteralPath $temp.FullName -Recurse -Force
            }
        }
    }
}
& $binary $Mode
