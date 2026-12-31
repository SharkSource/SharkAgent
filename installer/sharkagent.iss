; Instalador do SharkAgent (Inno Setup 6), gerado por app\examples\package.rs.
;
; Instala só para o usuário atual, sem pedir administrador. O WinUI e as bibliotecas do Visual C++
; vão junto; os modelos de voz e de ditado, se pedidos, são baixados do Hugging Face.

#ifndef Version
  #error Defina a versão: /DVersion=1.2.3
#endif
#ifndef Packages
  #error Defina a pasta dos pacotes: /DPackages=C:\...\app\target\packages
#endif

[Setup]
AppId={{B7D6B0B4-2C1E-4C5C-8E0B-8A6B3C0F52D9}
AppName=SharkAgent
AppVersion={#Version}
AppPublisher=SharkSource
AppPublisherURL=https://github.com/SharkSource/SharkAgent
VersionInfoVersion={#Version}
DefaultDirName={localappdata}\Programs\SharkAgent
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
MinVersion=10.0.17763
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Com o app aberto, o instalador avisa e o fecha antes de trocar os arquivos.
CloseApplications=force
RestartApplications=no
OutputDir={#Packages}
OutputBaseFilename=sharkagent-{#Version}-instalador
SetupIconFile=..\app\assets\shark.ico
UninstallDisplayIcon={app}\SharkAgent.exe
UninstallDisplayName=SharkAgent
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes

[Languages]
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "voz"; Description: "Voz e ditado (baixa 1,5 GB na primeira vez)"
Name: "area"; Description: "Criar um atalho na área de trabalho"; Flags: unchecked

[Files]
Source: "{#Packages}\x64\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

; Até a 0.1.1, o atalho ficava fora da pasta SharkApps.
[InstallDelete]
Type: files; Name: "{userprograms}\SharkAgent.lnk"

; Sem uma conversa anterior, o app começa na pasta de onde foi aberto.
[Icons]
Name: "{userprograms}\SharkApps\SharkAgent"; Filename: "{app}\SharkAgent.exe"; WorkingDir: "{userdocs}"
Name: "{userdesktop}\SharkAgent"; Filename: "{app}\SharkAgent.exe"; WorkingDir: "{userdocs}"; Tasks: area

; Fica quando ainda há outro app nela.
[UninstallDelete]
Type: dirifempty; Name: "{userprograms}\SharkApps"
; O ícone dos avisos do Windows.
Type: files; Name: "{userappdata}\SharkAgent\shark.png"
; O instalador que a atualização baixou.
Type: filesandordirs; Name: "{userappdata}\SharkAgent\update"
; A ponte com o Claude Code e o SDK dela, que o app baixa de novo se precisar.
Type: filesandordirs; Name: "{userappdata}\SharkAgent\bridge"

; O nome e o ícone do app nos avisos do Windows, que o app grava ao mostrar o primeiro.
[Registry]
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\SharkSource.SharkAgent"; Flags: dontcreatekey uninsdeletekey

[Run]
Filename: "{app}\SharkAgent.exe"; WorkingDir: "{userdocs}"; Description: "Abrir o SharkAgent"; Flags: nowait postinstall skipifsilent
Filename: "{app}\SharkAgent.exe"; Parameters: "{code:OQueAbrir}"; WorkingDir: "{userdocs}"; Flags: nowait skipifnotsilent; Check: PediuParaAbrir

[Code]
const
  { Cada repositório fica preso a uma revisão, e cada arquivo, à sua soma SHA-256. }
  Fala = 'Masterx/chatterbox-multilingual-v3-ONNX/resolve/19b94afe41de738624b2f3afc75b4cd56221fbeb/';
  Som = 'KitsuMate/chatterbox-multilingual-v3-onnx/resolve/3f44461db006cc1ffb553cda02d6f6841125288a/';
  Ditado = 'istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/12905fe4f1766394867ef901b8ef4673a1f4fe2b/';

var
  Pagina: TDownloadWizardPage;

function Dados: String;
begin
  Result := ExpandConstant('{userappdata}\SharkAgent');
end;

procedure InitializeWizard;
begin
  Pagina := CreateDownloadPage('Voz e ditado', 'Baixando os modelos do Hugging Face (1,5 GB ao todo). Os que já estão neste computador não são baixados de novo.', nil);
end;

{ Baixa um arquivo para a pasta dada, se ele ainda não estiver lá inteiro. }
procedure Baixar(Origem, Pasta, Nome, Soma: String);
var
  Destino, Temporario: String;
begin
  Destino := Dados + '\' + Pasta + '\' + Nome;
  if FileExists(Destino) and (CompareText(GetSHA256OfFile(Destino), Soma) = 0) then
    Exit;
  Pagina.Clear;
  Pagina.Add('https://huggingface.co/' + Origem + Nome, Pasta + '-' + Nome, Soma);
  Pagina.Download;
  Temporario := ExpandConstant('{tmp}\') + Pasta + '-' + Nome;
  if not ForceDirectories(Dados + '\' + Pasta) then
    RaiseException('não foi possível criar a pasta ' + Pasta + '.');
  DeleteFile(Destino);
  { Entre discos diferentes não dá para mover, só copiar. }
  if not RenameFile(Temporario, Destino) then
  begin
    if not FileCopy(Temporario, Destino, False) then
      RaiseException('não foi possível gravar ' + Nome + '.');
    DeleteFile(Temporario);
  end;
end;

procedure BaixarModelos;
begin
  Baixar(Fala, 'voice', 'tokenizer.json', '8763bb615f5e0ad49fbb53b65d371e37961f64bb0a55b96c0205f4a59ba5be13');
  Baixar(Fala + 'onnx/', 'voice', 'embed_tokens.onnx', 'c8dd692ee8dfc9099baf39c8074e9bcc0a760e8c25ae1cac4a8c62c7cf4536bc');
  Baixar(Fala + 'onnx/', 'voice', 'embed_tokens.onnx_data', 'd263116bec8ae582953c99bdffa9ecd53914d1ae2732da8455e361ed5baa2a9a');
  Baixar(Fala + 'onnx/', 'voice', 'language_model_q4.onnx', '91846c24706116f87b39aac5b13aa1a67243b6f973bc433327d143b8eff9fde6');
  Baixar(Fala + 'onnx/', 'voice', 'language_model_q4.onnx_data', '621a963492f871ccc841592c6ca117bf88dbea4c0c25d61be4391197c8b878b0');
  Baixar(Som + 'onnx/', 'voice', 'flow_prepare_slim.onnx', '017b89038172ba02a3aa099b8de0804fd7573ab34089a23947aa1fde4eed5d2d');
  Baixar(Som + 'onnx/', 'voice', 'flow_prepare_slim.onnx.data', '63e02f938147256fda34cbfa80e0d03abecdbbe02cc64f96b6b5762ea586f469');
  Baixar(Som + 'onnx/', 'voice', 'flow_step_fp16.onnx', '38d69d938b6a3a06cc5807fe2e1d54f8fbcda1358b65eb6095e83c45bba56149');
  Baixar(Som + 'onnx/', 'voice', 'flow_step_fp16.onnx.data', '4830432892cda6077372e70e08f65b3be039eec53bf006cb59f0c67e5ad22587');
  Baixar(Som + 'onnx/', 'voice', 'vocoder_prefix_sum.onnx', 'b460bc8ba7ff04966e33475a3928dc1e89aa8dd21f287d5685fd856d724d6b9f');
  Baixar(Som + 'onnx/', 'voice', 'vocoder_prefix_sum.onnx.data', '7e0887b8eda26d789beecb1ea761469276309f8191bd0c1655a57b3c90bdf100');
  Baixar(Ditado, 'dictation', 'vocab.txt', 'd58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d');
  Baixar(Ditado, 'dictation', 'nemo128.onnx', '52a876971ab68a567d3654ae5790234601146ca2808381204e00fdc5b99a3c07');
  Baixar(Ditado, 'dictation', 'decoder_joint-model.int8.onnx', 'f47653b884df8e3ff8fb8153140398c2e3cbc76ef90d1265e2051041e6822c2c');
  Baixar(Ditado, 'dictation', 'encoder-model.int8.onnx', 'e8d4ad9e39f32d3fa75d7b688bd125fb9e4e471f84ef633254d8407982c80642');
end;

{ O app aberto no meio da troca vê o aviso "instalando", deixa em "reabrir" o que era para abrir e sai;
  veja app\src\update.rs. }
function Atualizacao(Nome: String): String;
begin
  Result := ExpandConstant('{userappdata}\SharkAgent\update\') + Nome;
end;

function PediuParaAbrir: Boolean;
begin
  DeleteFile(Atualizacao('instalando'));
  Result := (ExpandConstant('{param:ABRIR|0}') = '1') or FileExists(Atualizacao('reabrir'));
end;

function OQueAbrir(Parametro: String): String;
var
  Texto: AnsiString;
begin
  Result := '';
  if LoadStringFromFile(Atualizacao('reabrir'), Texto) then
    Result := UTF8Decode(Texto);
  DeleteFile(Atualizacao('reabrir'));
end;

procedure DeinitializeSetup;
begin
  DeleteFile(Atualizacao('instalando'));
  DeleteFile(Atualizacao('reabrir'));
end;

procedure AvisarOApp;
begin
  DeleteFile(Atualizacao('reabrir'));
  ForceDirectories(Atualizacao(''));
  SaveStringToFile(Atualizacao('instalando'), '', False);
end;

{ Sem os modelos o app funciona, só que calado: a falha não precisa impedir a instalação. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Motivo: String;
begin
  Result := '';
  if not WizardIsTaskSelected('voz') then
  begin
    AvisarOApp;
    Exit;
  end;
  Motivo := '';
  Pagina.Show;
  try
    try
      BaixarModelos;
    except
      Motivo := GetExceptionMessage;
    end;
  finally
    Pagina.Hide;
  end;
  if Motivo = '' then
  begin
    AvisarOApp;
    Exit;
  end;
  Log('Modelos: ' + Motivo);
  if SuppressibleMsgBox('A voz e o ditado não foram baixados por inteiro: ' + Motivo + #13#10#13#10 + 'Instalar o SharkAgent sem eles? Para tentar de novo depois, abra este instalador outra vez; o que já foi baixado é aproveitado.', mbConfirmation, MB_YESNO, IDNO) <> IDYES then
    Result := 'Os modelos de voz não foram baixados. Tente de novo ou volte e desmarque "Voz e ditado".'
  else
    AvisarOApp;
end;

{ Primeiro pede para a janela fechar, para o app gravar o que falta; depois encerra. }
procedure FecharPrograma;
var
  Codigo: Integer;
begin
  if Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM SharkAgent.exe', '', SW_HIDE, ewWaitUntilTerminated, Codigo) and (Codigo = 0) then
    Sleep(3000);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /T /IM SharkAgent.exe', '', SW_HIDE, ewWaitUntilTerminated, Codigo);
end;

procedure CurUninstallStepChanged(Etapa: TUninstallStep);
begin
  if Etapa = usUninstall then
    FecharPrograma;
  if (Etapa = usPostUninstall) and DirExists(Dados) then
    if SuppressibleMsgBox('Apagar também as conversas, a chave de API, as skills e os modelos de voz?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      DelTree(Dados, True, True, True);
end;
