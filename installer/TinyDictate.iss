; TinyDictate Inno Setup 6 installer script.
; Build with tools\package.ps1 (passes AppVersion and OutputDir), which emits
; the stable asset name dist\TinyDictate-Setup-x64.exe so README links under
; /releases/latest/download/ keep working across versions.
;
; The setup asks the user to pick a language first (English / فارسی) and
; writes the chosen interface language into config.txt as ui_language=en|fa.

#ifndef AppVersion
  #define AppVersion "0.3.1"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

#define MyAppName "TinyDictate"
#define MyAppPublisher "TinyDictate"
#define MyAppURL "https://github.com/ErfanSH78/TinyDictate"

[Setup]
AppId={{7E2C4B1A-9D3F-4A6E-B8C2-5F1A0D3E6B74}
AppName={#MyAppName}
AppVersion={#AppVersion}
AppVerName={#MyAppName} {#AppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=TinyDictate-Setup-x64
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\tinydictate.exe
UninstallDisplayName={#MyAppName}
LicenseFile=..\LICENSE
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
AllowNoIcons=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "persian"; MessagesFile: "languages\Farsi.isl"

[CustomMessages]
english.AdditionalTasks=Optional tasks
persian.AdditionalTasks=کارهای اختیاری
english.AutoStartTask=Start TinyDictate with Windows
persian.AutoStartTask=اجرای خودکار TinyDictate با ویندوز
english.DesktopIconTask=Create a desktop shortcut
persian.DesktopIconTask=ساخت میان‌بر روی دسکتاپ
english.LaunchTinyDictate=Launch TinyDictate
persian.LaunchTinyDictate=اجرای TinyDictate
english.UninstallTinyDictate=Uninstall TinyDictate
persian.UninstallTinyDictate=حذف TinyDictate

[Tasks]
Name: "startup"; Description: "{cm:AutoStartTask}"; GroupDescription: "{cm:AdditionalTasks}"; Flags: checkedonce
Name: "desktopicon"; Description: "{cm:DesktopIconTask}"; GroupDescription: "{cm:AdditionalTasks}"; Flags: unchecked

[Files]
Source: "..\target\release\tinydictate.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\models\*"; DestDir: "{app}\models"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.fa.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "TinyDictate"; ValueData: """{app}\tinydictate.exe"""; Tasks: startup; Flags: uninsdeletevalue

[Icons]
Name: "{group}\TinyDictate"; Filename: "{app}\tinydictate.exe"; WorkingDir: "{app}"
Name: "{group}\{cm:UninstallTinyDictate}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\TinyDictate"; Filename: "{app}\tinydictate.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\tinydictate.exe"; Description: "{cm:LaunchTinyDictate}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\config.txt"

[Code]
function ChosenUiCode: String;
begin
  { The setup language doubles as the interface language of the app. }
  if ActiveLanguage = 'persian' then
    Result := 'fa'
  else
    Result := 'en';
end;

procedure WriteOrUpdateConfig;
var
  ConfigPath: String;
  Lines: TStringList;
  I: Integer;
  Found: Boolean;
  FoundLang: Boolean;
  UiLine: String;
begin
  ConfigPath := ExpandConstant('{app}\config.txt');
  UiLine := 'ui_language=' + ChosenUiCode;
  Lines := TStringList.Create;
  try
    if FileExists(ConfigPath) then
      Lines.LoadFromFile(ConfigPath)
    else
    begin
      Lines.Add('hotkey=F9');
      Lines.Add('language=auto');
      Lines.Add('idle_unload_sec=45');
      Lines.Add('overlay=1');
    end;
    Found := False;
    for I := 0 to Lines.Count - 1 do
      if Pos('ui_language=', Lines[I]) = 1 then
      begin
        Lines[I] := UiLine;
        Found := True;
      end;
    if not Found then
      Lines.Add(UiLine);
    { The first auto dictation starts in the setup language's spoken code
      (fa for Persian setup, en for English setup). Upgrades keep an existing
      remembered language; old configs without the key get one added. }
    FoundLang := False;
    for I := 0 to Lines.Count - 1 do
      if Pos('auto_last_lang=', Lines[I]) = 1 then
        FoundLang := True;
    if not FoundLang then
      Lines.Add('auto_last_lang=' + ChosenUiCode);
    Lines.SaveToFile(ConfigPath);
  finally
    Lines.Free;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    WriteOrUpdateConfig;
end;
