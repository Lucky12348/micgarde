# Compile MicGarde : l'APO (DLL chargée par audiodg) puis l'application qui l'embarque.
# Résultat : dist\MicGarde.exe (un seul fichier).
#
# Prérequis : Rust (toolchain x86_64-pc-windows-gnu) et MinGW-w64 (gcc, windres, dlltool).
# Le script cherche MinGW dans le PATH, sinon dans %LOCALAPPDATA%\Programs\winlibs\mingw64\bin.

$ErrorActionPreference = 'Continue' # cargo écrit sa progression sur stderr ; on se fie aux codes de retour
$root = $PSScriptRoot

$paths = @("$env:USERPROFILE\.cargo\bin")
if (-not (Get-Command gcc -ErrorAction SilentlyContinue)) {
    $winlibs = "$env:LOCALAPPDATA\Programs\winlibs\mingw64\bin"
    if (-not (Test-Path "$winlibs\gcc.exe")) { throw "MinGW-w64 introuvable : installe WinLibs (MSVCRT) ou ajoute gcc au PATH" }
    $paths += $winlibs
}
$env:Path = ($paths -join ';') + ';' + $env:Path

Push-Location $root
try {
    cargo build --release -p micgarde-apo
    if ($LASTEXITCODE -ne 0) { throw "Échec de la compilation de l'APO" }
    cargo build --release -p micgarde
    if ($LASTEXITCODE -ne 0) { throw "Échec de la compilation de l'application" }
    New-Item -ItemType Directory -Force "$root\dist" | Out-Null
    Copy-Item "$root\target\release\micgarde.exe" "$root\dist\MicGarde.exe" -Force
    "dist\MicGarde.exe : {0:N1} Mo" -f ((Get-Item "$root\dist\MicGarde.exe").Length / 1MB)
}
finally { Pop-Location }
