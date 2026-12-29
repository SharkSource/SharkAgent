# Instala, abre, atualiza e desinstala o SharkAgent de verdade, conferindo cada etapa.
#
# Feito para uma máquina descartável: no fim, o programa fica desinstalado.

param(
    [Parameter(Mandatory)] [string] $Packages,
    # Baixa também os modelos e espera a voz ficar pronta.
    [switch] $Voice
)

$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'Este teste desinstala o SharkAgent. Para rodá-lo mesmo assim, defina CI=true.' }

$app = "$env:LOCALAPPDATA\Programs\SharkAgent"
$data = "$env:APPDATA\SharkAgent"
$program = "$app\SharkAgent.exe"
$programs = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs"
$shortcut = "$programs\SharkApps\SharkAgent.lnk"
$oldShortcut = "$programs\SharkAgent.lnk" # onde ficava até a 0.1.1
$silent = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
if ((Test-Path $app) -or (Test-Path $data)) { throw 'O SharkAgent já foi usado nesta máquina.' }

function Confirm-That([string] $what, $result) {
    if (-not $result) { throw "FALHOU: $what" }
    Write-Host "ok: $what"
}

function Wait-Until([int] $seconds, [scriptblock] $condition) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $seconds) {
        if (& $condition) { return $true }
        Start-Sleep -Milliseconds 200
    }
    $false
}

function Install-App([string] $tasks) {
    $log = Join-Path $temporary 'instalacao.log'
    $process = Start-Process $installer -ArgumentList ($silent + "/TASKS=`"$tasks`"" + "/LOG=`"$log`"") -PassThru -Wait
    if ($process.ExitCode) { Get-Content $log -Tail 40 | Write-Host }
    Confirm-That "instalação terminou com código $($process.ExitCode)" ($process.ExitCode -eq 0)
}

function Open-App([string] $picture) {
    $window = Start-Process $program -PassThru
    $opened = Wait-Until 90 { $window.Refresh(); $window.HasExited -or $window.MainWindowHandle -ne 0 }
    if ($window.HasExited) { Get-Content "$data\sharkagent.log" -ErrorAction SilentlyContinue | Write-Host }
    if ($opened) { Start-Sleep -Seconds 5 }
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    try {
        $area = [Windows.Forms.Screen]::PrimaryScreen.Bounds
        $image = [Drawing.Bitmap]::new($area.Width, $area.Height)
        [Drawing.Graphics]::FromImage($image).CopyFromScreen(0, 0, 0, 0, $image.Size)
        $image.Save((Join-Path $PWD $picture))
    } catch { Write-Host "sem captura: $_" }
    # Depois da captura, que mostra o aviso do Windows quando ele se recusa a abrir o programa.
    Confirm-That 'a janela abriu' ($opened -and -not $window.HasExited)
    $window.Refresh()
    Confirm-That 'continua aberta' (-not $window.HasExited)
    $window
}

$installer = (Get-Item "$Packages\sharkagent-*-instalador.exe").FullName
$zip = (Get-Item "$Packages\sharkagent-*-x64.zip").FullName
$temporary = Join-Path ([IO.Path]::GetTempPath()) "sharkagent-teste-$PID"
Expand-Archive $zip $temporary
# Pelo registro: o Get-AppxPackage não funciona no PowerShell 7 de todo Windows.
$known = 'HKCU:\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages'
$runtime = Get-ChildItem $known -ErrorAction SilentlyContinue | Where-Object PSChildName -like 'Microsoft.WindowsAppRuntime.2_*'
Write-Host "Windows App Runtime nesta máquina: $($runtime.PSChildName ?? 'ausente')"

if ($Voice) {
    New-Item -ItemType Directory $data | Out-Null
    '{"read_aloud": true}' | Set-Content "$data\settings.json"
}
New-Item -ItemType File -Force $oldShortcut | Out-Null
Install-App ($Voice ? 'voz' : '')
Confirm-That 'o executável é o do pacote' ((Get-FileHash $program).Hash -eq (Get-FileHash "$temporary\SharkAgent.exe").Hash)
Confirm-That 'licenças instaladas' (Test-Path "$app\LICENCAS-DE-TERCEIROS.txt")
Confirm-That 'atalho no Menu Iniciar, na pasta SharkApps' (Test-Path $shortcut)
Confirm-That 'o atalho antigo saiu' (-not (Test-Path $oldShortcut))

$window = Open-App 'janela.png'
# O que não é do Windows tem de vir da pasta do app, e não de algo que só esta máquina tenha.
$foreign = $window.Modules.FileName | Where-Object { $_ -notlike "$app\*" -and $_ -notlike "$env:SystemRoot\*" }
Confirm-That "nada carregado de fora do app e do Windows: $foreign" (-not $foreign)
foreach ($name in 'Microsoft.ui.xaml.dll', 'DirectML.dll', 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
    Confirm-That "$name veio com o app" ($window.Modules.FileName -contains "$app\$name")
}
Confirm-That 'as configurações foram criadas' (Wait-Until 20 { Test-Path "$data\providers.json" })
if ($Voice) {
    $ready = Wait-Until 600 { (Get-Content "$data\sharkagent.log" -Raw -ErrorAction SilentlyContinue) -match 'voz: ' }
    Get-Content "$data\sharkagent.log" | Write-Host
    Confirm-That 'a voz respondeu' $ready
    Confirm-That 'a voz ficou pronta' ((Get-Content "$data\sharkagent.log" -Raw) -match 'voz: pronta')
    Confirm-That 'o ditado foi baixado' (Test-Path "$data\dictation\encoder-model.int8.onnx")
}

# Por cima do app aberto, como em uma atualização. Os modelos não são baixados de novo.
$clock = [Diagnostics.Stopwatch]::StartNew()
Install-App ($Voice ? 'voz' : '')
Confirm-That "a atualização fechou a janela e levou $([int] $clock.Elapsed.TotalSeconds) s" $window.HasExited
$window = Open-App 'janela-atualizada.png'

# Continua aberta de propósito: o desinstalador precisa fechá-la.
# O que a atualização baixou não conta: sai junto com o programa.
$count = { @(Get-ChildItem $data -Recurse -File | Where-Object FullName -NotLike "$data\update\*").Count }
$before = & $count
$process = Start-Process "$app\unins000.exe" -ArgumentList $silent -PassThru -Wait
Confirm-That "desinstalação terminou com código $($process.ExitCode)" ($process.ExitCode -eq 0)
Confirm-That 'o programa foi fechado e removido' (Wait-Until 30 { $window.HasExited -and -not (Test-Path $app) })
Confirm-That 'atalho e pasta removidos' (Wait-Until 10 { -not (Test-Path (Split-Path $shortcut)) })
Confirm-That 'os dados do usuário ficaram' ((& $count) -ge $before)
Confirm-That 'o instalador baixado saiu' (-not (Test-Path "$data\update"))

Remove-Item $temporary -Recurse -Force
Write-Host 'instalador aprovado'
