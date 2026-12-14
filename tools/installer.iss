; JiaoLongControl 安装程序脚本 (Inno Setup 6)
;
; 用法 (由 tools/pack-release.ps1 调用):
;   ISCC.exe /DAppVersion=10.22.0 installer.iss
;
; 注意:
;   1. [Files] 里的 Excludes 排除了 config\ —— 升级安装时不会覆盖用户的
;      config.yaml 与 config/adaptive-fan.json; 卸载时同样不删除 config。
;   2. 自动更新 (InnoUpdater) 会以 /SILENT /SUPPRESSMSGBOXES /NORESTART 运行本安装包,
;      因此不要在这里依赖任何交互向导页。

#define MyAppName "JiaoLongControl"
#define MyAppExeName "JiaoLongControl.exe"
#define MyAppPublisher "YFantasyXX"
#define MyAppURL "https://github.com/YFantasyXX/JiaolongControl-F"

; 发布目录: 优先用 pack-release.ps1 传入的 JLC_PUBLISH (自包含发布在 win-x64 子目录),
; 未传时回退到自包含默认路径
#define PublishDir GetEnv("JLC_PUBLISH")
#if PublishDir == ""
  #define PublishDir "..\JiaoLongControl\bin\x64\Release\net8.0-windows10.0.19041.0\win-x64\publish"
#endif

; 版本号来源: 优先命令行 /DAppVersion=..., 否则读环境变量 JLC_VERSION (由 pack-release.ps1 设置)
#ifndef AppVersion
  #define AppVersion GetEnv("JLC_VERSION")
#endif
#if AppVersion == ""
  #define AppVersion "0.0.0"
#endif

[Setup]
; AppId 固定不变, 升级安装才会识别为同一应用; 与上游安装包刻意使用不同 GUID
AppId={{7F3C9A24-5D18-4E6B-9A21-C4E8B0D5F712}
AppName={#MyAppName}
AppVersion={#AppVersion}
AppVerName={#MyAppName} {#AppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
VersionInfoVersion={#AppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Setup

DefaultDirName={autopf}\JiaoLongControl
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
AllowNoIcons=yes

; 程序清单要求管理员权限, 安装也一并提权, 避免写入 Program Files 失败
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

OutputDir=..\..\dist
OutputBaseFilename=JiaoLongControl-v{#AppVersion}_Setup
SetupIconFile=..\JiaoLongControl\Server\Resources\Icons\app.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

; 升级时若程序仍在托盘运行, 交给 Restart Manager 处理
CloseApplications=yes
RestartApplications=no

UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName} {#AppVersion}

[Languages]
; 只保留简体中文: 单语言时不会先弹语言选择框, 双击即进中文向导。
; 需要英文界面时加回: Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "chinesesimplified"; MessagesFile: "lang\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; 全量拷贝发布目录, 但绝不带 config (用户配置与学习数据)
Source: "{#PublishDir}\*"; DestDir: "{app}"; \
    Excludes: "config\*,config\*.*,*.pdb"; \
    Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; \
    Flags: nowait postinstall skipifsilent

[UninstallDelete]
; 只清理自身安装的文件, 不触碰 {app}\config (用户配置与学习数据保留)
Type: filesandordirs; Name: "{app}\WebView2UserData"
