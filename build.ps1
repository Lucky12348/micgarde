# Compile MicGarde : l'APO (DLL chargée par audiodg) puis l'application qui l'embarque,
# et l'installateur si Inno Setup 6 est présent.
# Résultat : dist\MicGarde.exe (un seul fichier) et dist\MicGarde-Setup-<version>.exe
#
# Prérequis : Rust (toolchain x86_64-pc-windows-gnu) et MinGW-w64 (gcc, windres, dlltool).
# Le script cherche MinGW dans le PATH, sinon dans %LOCALAPPDATA%\Programs\winlibs\mingw64\bin.
# Installateur (facultatif) : Inno Setup 6 — https://jrsoftware.org/isdl.php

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

    # Icône générée par build.rs (dossier de sortie le plus récent du paquet micgarde)
    $ico = Get-ChildItem "$root\target\release\build" -Recurse -Filter micgarde.ico -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($ico) { Copy-Item $ico.FullName "$root\dist\MicGarde.ico" -Force }

    $iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") |
        Where-Object { Test-Path $_ } | Select-Object -First 1
    if ($iscc) {
        $version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
        & $iscc /Q "/DAppVersion=$version" "$root\installer\MicGarde.iss"
        if ($LASTEXITCODE -ne 0) { throw "Échec de la création de l'installateur" }
        "dist\MicGarde-Setup-$version.exe : {0:N1} Mo" -f ((Get-Item "$root\dist\MicGarde-Setup-$version.exe").Length / 1MB)
    } else {
        "Inno Setup 6 absent : installateur non créé (https://jrsoftware.org/isdl.php)"
    }
}
finally { Pop-Location }
