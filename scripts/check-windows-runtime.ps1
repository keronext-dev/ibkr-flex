param(
    [Parameter(Mandatory = $true)]
    [string]$Executable
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not (Test-Path -LiteralPath $Executable -PathType Leaf)) {
    throw "Windows executable not found: $Executable"
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere -PathType Leaf)) {
    throw 'Visual Studio Build Tools discovery utility was not found on this CI runner.'
}

$installationPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ([string]::IsNullOrWhiteSpace($installationPath)) {
    throw 'Visual Studio C++ build tools were not found on this CI runner.'
}

$dumpbin = Get-ChildItem -Path (Join-Path $installationPath 'VC\Tools\MSVC') -Filter dumpbin.exe -Recurse |
    Where-Object { $_.FullName -match 'Hostx64\\x64\\dumpbin\.exe$' } |
    Sort-Object FullName -Descending |
    Select-Object -First 1
if ($null -eq $dumpbin) {
    throw 'dumpbin.exe was not found in the Visual Studio C++ build tools.'
}

$output = & $dumpbin.FullName /DEPENDENTS $Executable
if ($LASTEXITCODE -ne 0) {
    throw "dumpbin failed while inspecting $Executable."
}

$dependencies = @(
    $output |
        ForEach-Object { $_.Trim() } |
        Where-Object { $_ -match '^[A-Za-z0-9_.-]+\.dll$' } |
        ForEach-Object { $_.ToLowerInvariant() } |
        Sort-Object -Unique
)

if ($dependencies.Count -eq 0) {
    throw "No PE dependencies were found in dumpbin output for $Executable."
}

$forbidden = @(
    $dependencies | Where-Object {
        $_ -match '^(vcruntime\d+(?:_\d+)?|msvcp\d+(?:_\d+)?|msvcr\d+|ucrtbase|concrt\d+|vcamp\d+|vcomp\d+)\.dll$'
    }
)
if ($forbidden.Count -gt 0) {
    throw "The packaged executable depends on a Visual C++ runtime DLL: $($forbidden -join ', '). Static CRT linkage is required."
}

Write-Host "PE dependencies: $($dependencies -join ', ')"
Write-Host 'No external Visual C++ runtime dependency found.'
