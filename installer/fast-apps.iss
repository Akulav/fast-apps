; Fast Apps Windows setup (Inno Setup 6). Per user, no administrator rights, with an uninstaller.
;
;   iscc installer\fast-apps.iss
;
; The same file updates: run over an existing install it finds the previous folder by itself (same AppId +
; UsePreviousAppDir) and replaces the programs. That includes Fast Photo Viewer 1.x, which this grew out of.
; The launcher (crates/common/src/update.rs) runs it as
;   ...-setup.exe /SILENT /SUPPRESSMSGBOXES /NORESTART /LAUNCH=1 /DIR=<folder> [/ADD=<component>]
;
; It never installs the search service: that needs an administrator, and the user turns it on in the apps.

#ifndef AppVersion
  ; scripts\bump-version.ps1 keeps this in sync with Cargo.toml
  #define AppVersion "2.14.0"
#endif
#ifndef Built
  ; where cargo put the programs
  #define Built "..\target\release"
#endif
#define Name "Fast Apps"
#define Url "https://github.com/Akulav/fast-apps"
#define Photo "Fast Photo Viewer"
#define PhotoKey "Software\Akulav\Fast Photo Viewer"
#define ProgId "Akulav.FastPhotoViewer"
#define Video "Fast Video Viewer"
#define VideoKey "Software\Akulav\Fast Video Viewer"
#define VideoProgId "Akulav.FastVideoViewer"
#define Text "Fast Notepad"
#define TextKey "Software\Akulav\Fast Notepad"
#define TextProgId "Akulav.FastNotepad"
; the list in apps\photo-viewer\src\decode.rs (a test compares them)
#define Extensions "jpg,jpeg,jpe,jfif,png,apng,webp,gif,bmp,dib,avif,heic,heif,hif,jxl,tif,tiff,svg,svgz,ico,tga,dds,psd,qoi,hdr,exr,pbm,pgm,ppm,pnm,pam,ff,jxr,wdp,dng,cr2,cr3,nef,arw,orf,rw2,raf,pef,srw"
; the list in apps\video-viewer\src\main.rs
#define VideoExtensions "mp4,m4v,mov,mkv,webm,avi,wmv,asf,mpg,mpeg,ts,m2ts,mts,vob,3gp,3g2"
; the files of the languages in apps\notepad\src\lang.rs
#define TextExtensions "txt,text,c,h,cpp,hpp,cc,cxx,hh,hxx,ino,cs,csx,css,scss,less,diff,patch,go,html,htm,xhtml,vue,svelte,ini,cfg,conf,inf,properties,editorconfig,gitconfig,env,desktop,java,kt,kts,gradle,groovy,scala,js,jsx,ts,tsx,mjs,cjs,mts,cts,json,jsonc,json5,webmanifest,ipynb,log,lua,md,markdown,mkd,php,phtml,ps1,psm1,psd1,py,pyw,pyi,rb,rake,gemspec,rs,sh,bash,zsh,fish,profile,bashrc,zshrc,makefile,mk,gitignore,sql,toml,lock,xml,svg,xaml,xsd,xsl,xslt,csproj,vcxproj,props,targets,config,manifest,plist,rss,resx,iml,yml,yaml"

[Setup]
; never change the AppId: it is how an update or the uninstaller finds this install
AppId={{7C0D5E1B-3A94-4F2E-9B67-D1A8F04C52E3}
AppName={#Name}
AppVersion={#AppVersion}
AppVerName={#Name} {#AppVersion}
AppPublisher=Akulav
AppCopyright=Made by Akulav
AppPublisherURL={#Url}
AppSupportURL={#Url}/issues
AppUpdatesURL={#Url}/releases
VersionInfoCompany=Akulav
VersionInfoCopyright=Made by Akulav
VersionInfoProductName={#Name}
VersionInfoDescription={#Name} Setup
VersionInfoVersion={#AppVersion}
DefaultDirName={localappdata}\{#Name}
DisableWelcomePage=no
DisableDirPage=no
UsePreviousAppDir=yes
DisableProgramGroupPage=yes
DirExistsWarning=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=..\LICENSE
OutputDir=Output
OutputBaseFilename=FastApps-setup
SetupIconFile=..\assets\icons\fast-apps.ico
UninstallDisplayIcon={app}\fast-apps.exe
UninstallDisplayName={#Name}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=force
RestartApplications=no
ChangesAssociations=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Types]
Name: "all"; Description: "All apps"
Name: "custom"; Description: "Choose"; Flags: iscustom

; "systeminfo" and "leftovers" are what these two grew out of: with the old names, whoever chose them gets the new ones
[Components]
Name: "launcher"; Description: "Fast Apps: starts and updates the others"; Types: all custom; Flags: fixed
Name: "photos"; Description: "Fast Photo Viewer"; Types: all
Name: "videos"; Description: "Fast Video Viewer"; Types: all
Name: "files"; Description: "Fast Files: a file explorer"; Types: all
Name: "notepad"; Description: "Fast Notepad: a text editor with tabs, for huge files too"; Types: all
Name: "documents"; Description: "Fast Documents: finds words in PDFs and Word files"; Types: all
Name: "diskspace"; Description: "Fast Disk Space: what fills a disk"; Types: all
Name: "recovery"; Description: "Fast File Recovery: brings deleted files back"; Types: all
Name: "eraser"; Description: "Fast Disk Eraser: erases files for good"; Types: all
Name: "tasks"; Description: "Fast Task Manager: what the PC is doing"; Types: all
Name: "systeminfo"; Description: "Fast Settings: every setting of Windows, and everything about this PC"; Types: all
Name: "start"; Description: "Fast Start: a Start menu (you turn it on later)"; Types: all
Name: "taskbar"; Description: "Fast Taskbar: a clean taskbar (you turn it on later)"; Types: all
Name: "leftovers"; Description: "Fast Debloat: ads, tracking, unwanted apps and what they left behind"; Types: all
Name: "registry"; Description: "Fast Registry: a registry explorer"; Types: all
Name: "search"; Description: "Fast Search: instant search (you turn it on later)"; Types: all

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

; what was there and is not wanted anymore
[InstallDelete]
; until 2.8
Type: files; Name: "{app}\fast-system-info.exe"
Type: files; Name: "{autoprograms}\Fast System Info.lnk"
Type: files; Name: "{app}\fast-leftovers.exe"
Type: files; Name: "{autoprograms}\Fast Leftovers.lnk"
Type: files; Name: "{app}\fast-photo-viewer.exe"; Components: not photos
Type: files; Name: "{autoprograms}\{#Photo}.lnk"; Components: not photos
Type: files; Name: "{app}\fast-video-viewer.exe"; Components: not videos
Type: files; Name: "{autoprograms}\{#Video}.lnk"; Components: not videos
Type: files; Name: "{app}\fast-files.exe"; Components: not files
Type: files; Name: "{autoprograms}\Fast Files.lnk"; Components: not files
Type: files; Name: "{app}\fast-notepad.exe"; Components: not notepad
Type: files; Name: "{autoprograms}\{#Text}.lnk"; Components: not notepad
Type: files; Name: "{app}\fast-documents.exe"; Components: not documents
Type: files; Name: "{autoprograms}\Fast Documents.lnk"; Components: not documents
Type: files; Name: "{app}\fast-disk-space.exe"; Components: not diskspace
Type: files; Name: "{autoprograms}\Fast Disk Space.lnk"; Components: not diskspace
Type: files; Name: "{app}\fast-file-recovery.exe"; Components: not recovery
Type: files; Name: "{autoprograms}\Fast File Recovery.lnk"; Components: not recovery
Type: files; Name: "{app}\fast-disk-eraser.exe"; Components: not eraser
Type: files; Name: "{autoprograms}\Fast Disk Eraser.lnk"; Components: not eraser
Type: files; Name: "{app}\fast-task-manager.exe"; Components: not tasks
Type: files; Name: "{autoprograms}\Fast Task Manager.lnk"; Components: not tasks
Type: files; Name: "{app}\fast-settings.exe"; Components: not systeminfo
Type: files; Name: "{autoprograms}\Fast Settings.lnk"; Components: not systeminfo
Type: files; Name: "{app}\fast-start.exe"; Components: not start
Type: files; Name: "{autoprograms}\Fast Start.lnk"; Components: not start
Type: files; Name: "{app}\fast-taskbar.exe"; Components: not taskbar
Type: files; Name: "{autoprograms}\Fast Taskbar.lnk"; Components: not taskbar
Type: files; Name: "{app}\fast-debloat.exe"; Components: not leftovers
Type: files; Name: "{autoprograms}\Fast Debloat.lnk"; Components: not leftovers
Type: files; Name: "{app}\fast-registry.exe"; Components: not registry
Type: files; Name: "{autoprograms}\Fast Registry.lnk"; Components: not registry
Type: files; Name: "{app}\fast-search.exe"; Components: not search
Type: files; Name: "{autoprograms}\Fast Search.lnk"; Components: not (files and search)

[Files]
Source: "{#Built}\fast-apps.exe"; DestDir: "{app}"; Components: launcher; Flags: ignoreversion
Source: "{#Built}\fast-photo-viewer.exe"; DestDir: "{app}"; Components: photos; Flags: ignoreversion
Source: "{#Built}\fast-video-viewer.exe"; DestDir: "{app}"; Components: videos; Flags: ignoreversion
Source: "{#Built}\fast-files.exe"; DestDir: "{app}"; Components: files; Flags: ignoreversion
Source: "{#Built}\fast-notepad.exe"; DestDir: "{app}"; Components: notepad; Flags: ignoreversion
Source: "{#Built}\fast-documents.exe"; DestDir: "{app}"; Components: documents; Flags: ignoreversion
Source: "{#Built}\fast-disk-space.exe"; DestDir: "{app}"; Components: diskspace; Flags: ignoreversion
Source: "{#Built}\fast-file-recovery.exe"; DestDir: "{app}"; Components: recovery; Flags: ignoreversion
Source: "{#Built}\fast-disk-eraser.exe"; DestDir: "{app}"; Components: eraser; Flags: ignoreversion
Source: "{#Built}\fast-task-manager.exe"; DestDir: "{app}"; Components: tasks; Flags: ignoreversion
Source: "{#Built}\fast-settings.exe"; DestDir: "{app}"; Components: systeminfo; Flags: ignoreversion
Source: "{#Built}\fast-start.exe"; DestDir: "{app}"; Components: start; Flags: ignoreversion
Source: "{#Built}\fast-taskbar.exe"; DestDir: "{app}"; Components: taskbar; Flags: ignoreversion
Source: "{#Built}\fast-debloat.exe"; DestDir: "{app}"; Components: leftovers; Flags: ignoreversion
Source: "{#Built}\fast-registry.exe"; DestDir: "{app}"; Components: registry; Flags: ignoreversion
Source: "{#Built}\fast-search.exe"; DestDir: "{app}"; Components: search; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\fast-apps.exe"
Name: "{autoprograms}\{#Photo}"; Filename: "{app}\fast-photo-viewer.exe"; Components: photos
Name: "{autoprograms}\{#Video}"; Filename: "{app}\fast-video-viewer.exe"; Components: videos
Name: "{autoprograms}\Fast Files"; Filename: "{app}\fast-files.exe"; Components: files
Name: "{autoprograms}\{#Text}"; Filename: "{app}\fast-notepad.exe"; Components: notepad
Name: "{autoprograms}\Fast Documents"; Filename: "{app}\fast-documents.exe"; Components: documents
Name: "{autoprograms}\Fast Search"; Filename: "{app}\fast-files.exe"; Parameters: "--search"; IconFilename: "{app}\fast-search.exe"; Components: files and search
Name: "{autoprograms}\Fast Disk Space"; Filename: "{app}\fast-disk-space.exe"; Components: diskspace
Name: "{autoprograms}\Fast File Recovery"; Filename: "{app}\fast-file-recovery.exe"; Components: recovery
Name: "{autoprograms}\Fast Disk Eraser"; Filename: "{app}\fast-disk-eraser.exe"; Components: eraser
Name: "{autoprograms}\Fast Task Manager"; Filename: "{app}\fast-task-manager.exe"; Components: tasks
Name: "{autoprograms}\Fast Settings"; Filename: "{app}\fast-settings.exe"; Components: systeminfo
Name: "{autoprograms}\Fast Start"; Filename: "{app}\fast-start.exe"; Components: start
Name: "{autoprograms}\Fast Taskbar"; Filename: "{app}\fast-taskbar.exe"; Components: taskbar
Name: "{autoprograms}\Fast Debloat"; Filename: "{app}\fast-debloat.exe"; Components: leftovers
Name: "{autoprograms}\Fast Registry"; Filename: "{app}\fast-registry.exe"; Components: registry
Name: "{autodesktop}\{#Name}"; Filename: "{app}\fast-apps.exe"; Tasks: desktopicon

; what a power cut left behind while Fast Disk Eraser filled the free space
[UninstallRun]
Filename: "{app}\fast-disk-eraser.exe"; Parameters: "--clean"; Components: eraser; Flags: runhidden skipifdoesntexist; RunOnceId: "CleanEraser"
Filename: "{app}\fast-files.exe"; Parameters: "--stop-sharing"; Components: files; Flags: skipifdoesntexist; RunOnceId: "StopSharing"

; what Fast Documents keeps to search in, searches that Fast File Recovery kept, copies of deleted registry keys, and setups that updates left behind
[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\Akulav\Fast Documents"
Type: files; Name: "{%TEMP}\fast-apps-*-windows-x64-setup.exe"
Type: files; Name: "{localappdata}\Akulav\Fast File Recovery\*.ffrscan"
Type: files; Name: "{localappdata}\Akulav\Fast File Recovery\*.ffrscan.tmp"
Type: dirifempty; Name: "{localappdata}\Akulav\Fast File Recovery"
Type: files; Name: "{localappdata}\Akulav\Fast Settings\windows.txt"
Type: dirifempty; Name: "{localappdata}\Akulav\Fast Settings"
Type: files; Name: "{localappdata}\Akulav\Fast Leftovers\*.reg"
Type: dirifempty; Name: "{localappdata}\Akulav\Fast Leftovers"
Type: files; Name: "{localappdata}\Akulav\Fast Debloat\*.reg"
Type: dirifempty; Name: "{localappdata}\Akulav\Fast Debloat"
Type: files; Name: "{localappdata}\Akulav\Fast Registry\*.reg"
Type: dirifempty; Name: "{localappdata}\Akulav\Fast Registry"
Type: dirifempty; Name: "{localappdata}\Akulav"

; "Open with" and Settings > Default apps. Windows lets only the user choose the default.
[Registry]
Root: HKCU; Subkey: "Software\Akulav"; Flags: uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Akulav\Fast Apps"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Files"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Documents"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Disk Space"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast File Recovery"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Disk Eraser"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Task Manager"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Settings"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Start"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Taskbar"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Debloat"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Registry"; Flags: uninsdeletekey
; the names of two apps until 2.8: their settings move when the new ones start
Root: HKCU; Subkey: "Software\Akulav\Fast System Info"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Akulav\Fast Leftovers"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "{#PhotoKey}"; Flags: uninsdeletekey; Components: photos
Root: HKCU; Subkey: "{#PhotoKey}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#Photo}"; Components: photos
Root: HKCU; Subkey: "{#PhotoKey}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "A fast photo viewer, made by Akulav"; Components: photos
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#Photo}"; ValueData: "{#PhotoKey}\Capabilities"; Flags: uninsdeletevalue; Components: photos
Root: HKCU; Subkey: "Software\Classes\{#ProgId}"; ValueType: string; ValueData: "Picture"; Flags: uninsdeletekey; Components: photos
Root: HKCU; Subkey: "Software\Classes\{#ProgId}\DefaultIcon"; ValueType: string; ValueData: "{app}\fast-photo-viewer.exe,0"; Components: photos
Root: HKCU; Subkey: "Software\Classes\{#ProgId}\shell\open\command"; ValueType: string; ValueData: """{app}\fast-photo-viewer.exe"" ""%1"""; Components: photos
#define Rest Extensions + ","
#define Ext ""
#sub Associate
  #expr Ext = Copy(Rest, 1, Pos(",", Rest) - 1)
  #expr Rest = Copy(Rest, Pos(",", Rest) + 1)
Root: HKCU; Subkey: "{#PhotoKey}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".{#Ext}"; ValueData: "{#ProgId}"; Components: photos
Root: HKCU; Subkey: "Software\Classes\.{#Ext}\OpenWithProgids"; ValueType: string; ValueName: "{#ProgId}"; ValueData: ""; Flags: uninsdeletevalue; Components: photos
#endsub
#for {0; Len(Rest) > 0; 0} Associate
Root: HKCU; Subkey: "{#VideoKey}"; Flags: uninsdeletekey; Components: videos
Root: HKCU; Subkey: "{#VideoKey}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#Video}"; Components: videos
Root: HKCU; Subkey: "{#VideoKey}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "A fast video viewer, made by Akulav"; Components: videos
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#Video}"; ValueData: "{#VideoKey}\Capabilities"; Flags: uninsdeletevalue; Components: videos
Root: HKCU; Subkey: "Software\Classes\{#VideoProgId}"; ValueType: string; ValueData: "Video"; Flags: uninsdeletekey; Components: videos
Root: HKCU; Subkey: "Software\Classes\{#VideoProgId}\DefaultIcon"; ValueType: string; ValueData: "{app}\fast-video-viewer.exe,0"; Components: videos
Root: HKCU; Subkey: "Software\Classes\{#VideoProgId}\shell\open\command"; ValueType: string; ValueData: """{app}\fast-video-viewer.exe"" ""%1"""; Components: videos
#expr Rest = VideoExtensions + ","
#sub AssociateVideo
  #expr Ext = Copy(Rest, 1, Pos(",", Rest) - 1)
  #expr Rest = Copy(Rest, Pos(",", Rest) + 1)
Root: HKCU; Subkey: "{#VideoKey}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".{#Ext}"; ValueData: "{#VideoProgId}"; Components: videos
Root: HKCU; Subkey: "Software\Classes\.{#Ext}\OpenWithProgids"; ValueType: string; ValueName: "{#VideoProgId}"; ValueData: ""; Flags: uninsdeletevalue; Components: videos
#endsub
#for {0; Len(Rest) > 0; 0} AssociateVideo
Root: HKCU; Subkey: "{#TextKey}"; Flags: uninsdeletekey; Components: notepad
Root: HKCU; Subkey: "{#TextKey}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#Text}"; Components: notepad
Root: HKCU; Subkey: "{#TextKey}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "A fast text editor, made by Akulav"; Components: notepad
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#Text}"; ValueData: "{#TextKey}\Capabilities"; Flags: uninsdeletevalue; Components: notepad
Root: HKCU; Subkey: "Software\Classes\{#TextProgId}"; ValueType: string; ValueData: "Text"; Flags: uninsdeletekey; Components: notepad
Root: HKCU; Subkey: "Software\Classes\{#TextProgId}\DefaultIcon"; ValueType: string; ValueData: "{app}\fast-notepad.exe,0"; Components: notepad
Root: HKCU; Subkey: "Software\Classes\{#TextProgId}\shell\open\command"; ValueType: string; ValueData: """{app}\fast-notepad.exe"" ""%1"""; Components: notepad
#expr Rest = TextExtensions + ","
#sub AssociateText
  #expr Ext = Copy(Rest, 1, Pos(",", Rest) - 1)
  #expr Rest = Copy(Rest, Pos(",", Rest) + 1)
Root: HKCU; Subkey: "{#TextKey}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".{#Ext}"; ValueData: "{#TextProgId}"; Components: notepad
Root: HKCU; Subkey: "Software\Classes\.{#Ext}\OpenWithProgids"; ValueType: string; ValueName: "{#TextProgId}"; ValueData: ""; Flags: uninsdeletevalue; Components: notepad
#endsub
#for {0; Len(Rest) > 0; 0} AssociateText

[Run]
Filename: "{app}\fast-apps.exe"; Description: "{cm:LaunchProgram,{#Name}}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\fast-photo-viewer.exe"; Parameters: "--settings"; Description: "Make {#Photo} the default for photos"; Components: photos; Flags: nowait postinstall skipifsilent unchecked
; the icon next to the clock: ends at once unless there is a search service and the user wants it
Filename: "{app}\fast-apps.exe"; Parameters: "--tray"; Flags: nowait
; the parts that stay in the background: they end at once if the user doesn't want them
Filename: "{app}\fast-files.exe"; Parameters: "--dialogs"; Components: files; Flags: nowait
Filename: "{app}\fast-start.exe"; Parameters: "--menu"; Components: start; Flags: nowait
Filename: "{app}\fast-taskbar.exe"; Parameters: "--bar"; Components: taskbar; Flags: nowait
Filename: "{app}\fast-settings.exe"; Parameters: "--keys"; Components: systeminfo; Flags: nowait
; an update started by the launcher: open it again
Filename: "{app}\fast-apps.exe"; Flags: nowait; Check: LaunchAfterUpdate

[Code]
const
  ServiceKey = 'SYSTEM\CurrentControlSet\Services\AkulavFastSearch';

function LaunchAfterUpdate(): Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:LAUNCH|0}') = '1');
end;

// /ADD=files: an app on top of those installed already
procedure InitializeWizard();
var
  Added: String;
begin
  Added := ExpandConstant('{param:ADD|}');
  if Added <> '' then
    WizardSelectComponents(Added);
end;

// The service runs as the system, so taking it away needs an administrator: Windows asks once.
procedure RemoveService();
var
  Remover: String;
  Code: Integer;
begin
  if not RegKeyExists(HKLM, ServiceKey) then
    exit;
  Remover := ExpandConstant('{app}\fast-search.exe');
  if not FileExists(Remover) then
    Remover := ExpandConstant('{commonpf64}\Akulav\Fast Search\fast-search.exe');
  if not (ShellExec('runas', Remover, 'remove', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0)) then
    SuppressibleMsgBox('The search service is still there. To remove it, run this in a terminal as administrator:' + #13#10#13#10 +
      'sc.exe stop AkulavFastSearch & sc.exe delete AkulavFastSearch', mbInformation, MB_OK, IDOK);
end;

// Explorer gets Win+E and the folders back, if Fast Files had taken its place, and other programs their Open and Save windows.
procedure GiveBackExplorer();
var
  Code: Integer;
begin
  Exec(ExpandConstant('{app}\fast-files.exe'), '--give-back', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// The icon next to the clock, and that it starts with Windows.
procedure QuitTray();
var
  Code: Integer;
begin
  Exec(ExpandConstant('{app}\fast-apps.exe'), '--quit-tray', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// The Windows key opens Windows' own menu again.
procedure QuitStart();
var
  Code: Integer;
begin
  Exec(ExpandConstant('{app}\fast-start.exe'), '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// Windows' own taskbar is shown again.
procedure QuitTaskbar();
var
  Code: Integer;
begin
  Exec(ExpandConstant('{app}\fast-taskbar.exe'), '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// Win+I and the desktop's menu open Windows' own settings again. Only if the switch was ever used: an older version doesn't
// know this word.
procedure GiveBackSettings();
var
  Code: Integer;
begin
  if RegValueExists(HKCU, 'Software\Akulav\Fast Settings', 'Instead') then
    Exec(ExpandConstant('{app}\fast-settings.exe'), '--give-back', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// Files open with what opened them before, where an app of ours had taken a type that nothing opened. Only if it did: an
// older launcher doesn't know this word.
procedure GiveDefaults(App: String);
var
  Code: Integer;
begin
  if RegKeyExists(HKCU, 'Software\Akulav\' + App + '\Before') then
    Exec(ExpandConstant('{app}\fast-apps.exe'), '--give-defaults "' + App + '"', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// Notepad gets its place back, and what was never saved goes to the recycle bin.
procedure RemoveNotepad();
var
  Code: Integer;
begin
  Exec(ExpandConstant('{app}\fast-notepad.exe'), '--remove', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then
  begin
    QuitTray();
    RemoveService();
    GiveBackExplorer();
    RemoveNotepad();
    QuitStart();
    QuitTaskbar();
    GiveBackSettings();
    GiveDefaults('{#Photo}');
    GiveDefaults('{#Video}');
    GiveDefaults('{#Text}');
  end;
end;

procedure CurStepChanged(Step: TSetupStep);
begin
  if (Step = ssInstall) and not WizardIsComponentSelected('files') then
    GiveBackExplorer();
  if (Step = ssInstall) and not WizardIsComponentSelected('notepad') then
    RemoveNotepad();
  if (Step = ssInstall) and not WizardIsComponentSelected('start') then
    QuitStart();
  if (Step = ssInstall) and not WizardIsComponentSelected('taskbar') then
    QuitTaskbar();
  if (Step = ssInstall) and not WizardIsComponentSelected('systeminfo') then
    GiveBackSettings();
  if (Step = ssInstall) and not WizardIsComponentSelected('photos') then
    GiveDefaults('{#Photo}');
  if (Step = ssInstall) and not WizardIsComponentSelected('videos') then
    GiveDefaults('{#Video}');
  if (Step = ssInstall) and not WizardIsComponentSelected('notepad') then
    GiveDefaults('{#Text}');
end;
