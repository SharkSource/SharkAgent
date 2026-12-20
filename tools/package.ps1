# Gera os arquivos de uma versão em app\target\packages: zip, instalador e somas.
#
# O instalador exige o Inno Setup 6. Sem ele, só o zip é gerado.

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Join-Path (Split-Path $PSScriptRoot) 'app')

$version = (cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json).packages[0].version
$output = Join-Path $PWD 'target\packages'
if (Test-Path $output) { Remove-Item $output -Recurse -Force }
$folder = Join-Path $output 'x64'
New-Item -ItemType Directory $folder | Out-Null

# O Rust embute no executável os caminhos de quem compila, inclusive o nome do usuário.
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
$paths = [ordered]@{ $cargo = 'cargo'; "$PWD" = 'sharkagent'; (rustc --print sysroot) = 'rust' }
$flags = $paths.GetEnumerator() | ForEach-Object { "'--remap-path-prefix'"; "'$($_.Key)=$($_.Value)'" }
$config = Join-Path $output 'paths.toml'
@"
[target.'cfg(all(windows, target_env = "msvc"))']
rustflags = [$($flags -join ', ')]
"@ | Set-Content $config

# Com esta variável, o build.rs põe o Windows App Runtime ao lado do executável.
$env:SHARKAGENT_PACKAGE = '1'
try {
    cargo build --release --locked --target-dir target/package --config $config
} finally {
    $env:SHARKAGENT_PACKAGE = $null
}
$built = Join-Path $PWD 'target\package\release'
Copy-Item "$built\SharkAgent.exe", "$built\*.dll", "$built\*.pri" $folder
Get-ChildItem $built -Directory | Where-Object Name -notin 'build', 'deps', 'examples', 'incremental', '.fingerprint' |
    Copy-Item -Destination $folder -Recurse

# O ONNX Runtime usa as bibliotecas do Visual C++, que nem todo Windows tem.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$redist = & $vswhere -products * -latest -find 'VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT' | Select-Object -Last 1
if (-not $redist) { throw 'As bibliotecas do Visual C++ não foram encontradas.' }
foreach ($name in 'msvcp140.dll', 'msvcp140_1.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
    Copy-Item (Join-Path $redist $name) $folder
}

foreach ($name in 'SharkAgent.exe', 'DirectML.dll', 'Microsoft.WindowsAppRuntime.dll', 'Microsoft.ui.xaml.dll', 'resources.pri') {
    if (-not (Test-Path (Join-Path $folder $name))) { throw "Falta $name no pacote." }
}
$text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes("$folder\SharkAgent.exe"))
foreach ($forbidden in ':\Users\', "$PWD\") {
    if ($text.Contains($forbidden, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'O executável contém um caminho da máquina que o compilou.'
    }
}

cargo run --quiet --locked --example licenses -- (Join-Path $folder 'LICENCAS-DE-TERCEIROS.txt')
Compress-Archive "$folder\*" (Join-Path $output "sharkagent-$version-x64.zip")

$inno = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $inno) {
    $inno = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" |
        Where-Object { Test-Path $_ } | Select-Object -First 1
}
if ($inno) {
    & $inno /Qp "/DVersion=$version" "/DPackages=$output" ..\installer\sharkagent.iss
} elseif ($env:CI) {
    throw 'O Inno Setup não foi encontrado.'
} else {
    Write-Warning 'O Inno Setup não foi encontrado; o instalador não foi gerado.'
}

Get-ChildItem $output -File | Where-Object Name -like "sharkagent-$version*" | Sort-Object Name |
    ForEach-Object { "$((Get-FileHash $_).Hash.ToLower())  $($_.Name)" } |
    Set-Content (Join-Path $output 'SHA256SUMS.txt')
Get-Content (Join-Path $output 'SHA256SUMS.txt')
