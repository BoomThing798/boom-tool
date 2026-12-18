param([string]$MakeNsis)
$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot\.."
if (!$MakeNsis) {
    $MakeNsis = @(
        "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
        "$env:LOCALAPPDATA\electron-builder\Cache\nsis\nsis-3.0.4.1\makensis.exe"
    ) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
}
if (!$MakeNsis) { throw "Install NSIS 3 or specify -MakeNsis" }
New-Item -Type Directory -Force dist | Out-Null
& $MakeNsis /V2 /INPUTCHARSET UTF8 installer\boom.nsi
if ($LASTEXITCODE) { throw 'NSIS failed' }
Copy-Item target\release\boom-tool.exe dist\Boom-Desktop-x64.exe
Get-FileHash dist\Boom-Desktop-Setup-x64.exe,dist\Boom-Desktop-x64.exe |
    ForEach-Object { "$($_.Hash.ToLower())  $(Split-Path $_.Path -Leaf)" } |
    Set-Content dist\SHA256SUMS.txt -Encoding ascii
