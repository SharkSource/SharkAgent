# Gera o pacote da Microsoft Store em app\target\store. Sai sem assinatura: quem assina é a loja.
#
# O executável é o mesmo do instalador; o app percebe sozinho que está em um pacote.

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Join-Path (Split-Path $PSScriptRoot) 'app')

$app = 'SharkAgent'
$project = (cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json).packages[0]
$version = "$($project.version).0" # o quarto número é da loja

$built = 'target\packages\x64'
if (-not (Test-Path "$built\$app.exe")) { throw 'Rode antes, em app, cargo run --example package.' }
$output = Join-Path $PWD 'target\store'
if (Test-Path $output) { Remove-Item $output -Recurse -Force }
$folder = Join-Path $output 'x64'
Copy-Item $built $folder -Recurse
Copy-Item ..\store\images $folder -Recurse
$manifest = [IO.File]::ReadAllText("$PWD\..\store\AppxManifest.xml")
if (-not $manifest.Contains('Version="1.0.0.0"')) { throw 'O manifesto não tem o lugar da versão.' }

$kit = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\makeappx.exe" |
    Sort-Object { [version] $_.Directory.Parent.Name } | Select-Object -Last 1 -ExpandProperty DirectoryName
if (-not $kit) { throw 'O Windows SDK não foi encontrado.' }

# Dentro de um pacote, o Windows procura os componentes no manifesto do pacote, e não no que vai
# embutido no executável, usado pelo instalador: a lista sai dele.
$embedded = Join-Path $output 'embedded.manifest'
& "$kit\mt.exe" -nologo "-inputresource:$folder\$app.exe;#1" "-out:$embedded"
$components = foreach ($file in ([xml](Get-Content $embedded)).SelectNodes('//*[local-name()="file"]')) {
    $name = $file.GetAttribute('name')
    $classes = $file.SelectNodes('*[local-name()="activatableClass"]')
    if (-not $classes.Count -or -not (Test-Path "$folder\$name")) { continue }
    '    <Extension Category="windows.activatableClass.inProcessServer">'
    '      <InProcessServer>'
    "        <Path>$name</Path>"
    foreach ($class in $classes) {
        "        <ActivatableClass ActivatableClassId=`"$($class.GetAttribute('name'))`" ThreadingModel=`"both`" />"
    }
    '      </InProcessServer>'
    '    </Extension>'
}
if (-not $components) { throw 'O executável não traz a lista de componentes do Windows App Runtime.' }
$manifest = $manifest.Replace('</Package>', "  <Extensions>`n$($components -join "`n")`n  </Extensions>`n</Package>")
[IO.File]::WriteAllText("$folder\AppxManifest.xml", $manifest.Replace('Version="1.0.0.0"', "Version=`"$version`""))

# O índice de recursos junta as imagens de cada tamanho e os índices do Windows App Runtime. É feito
# à parte, só com eles: os arquivos que esses índices já citam entrariam duas vezes.
$source = Join-Path $output 'index'
New-Item -ItemType Directory $source | Out-Null
Copy-Item "$folder\images", "$folder\*.pri" $source -Recurse
$index = Join-Path $output 'priconfig.xml'
& "$kit\makepri.exe" createconfig /cf $index /dq pt-BR /pv 10.0.0 /o | Out-Null
$xml = [xml](Get-Content $index)
$xml.SelectNodes('//packaging') | ForEach-Object { [void] $_.ParentNode.RemoveChild($_) }
$xml.Save($index)
& "$kit\makepri.exe" new /pr $source /cf $index /mn "$folder\AppxManifest.xml" /of "$output\resources.pri" /o | Out-Null
Move-Item "$output\resources.pri" $folder -Force

$package = Join-Path $output "$($app.ToLower())-$($project.version)-store-x64.msix"
& "$kit\makeappx.exe" pack /d $folder /p $package /o | Out-Null
"$package ($([math]::Round((Get-Item $package).Length / 1MB, 1)) MB), versão $version"
