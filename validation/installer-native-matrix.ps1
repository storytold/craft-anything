# Temporary operator-owned validation only. Never run on a contributor or personal host.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('x64','arm64')][string]$Arch,
    [Parameter(Mandatory)][string]$Payload,
    [Parameter(Mandatory)][string]$Logs,
    [Parameter(Mandatory)][string]$ExpectedSource,
    [ValidateSet('controller','user-default','user-explicit-upgrade','user-refuse-machine-existing')][string]$Case = 'controller',
    [string]$ExpectedSid = ''
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
function Require([bool]$Condition,[string]$Message) {
    if (!$Condition) { throw $Message }; Write-Output "PASS $Message"
}
function IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    return ([Security.Principal.WindowsPrincipal]::new($identity)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}
function Products([string]$Hive) {
    $roots = @("$Hive\Software\Microsoft\Windows\CurrentVersion\Uninstall", "$Hive\Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Uninstall")
    $found = foreach ($root in $roots) {
        if (Test-Path -LiteralPath $root) {
            Get-ItemProperty -Path "$root\*" -ErrorAction SilentlyContinue | Where-Object {
                $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'Craft Anything'
            }
        }
    }
    return @($found | Sort-Object PSChildName -Unique)
}
function RegValue([string]$Path,[string]$Name) {
    try {
        $key = Get-Item -LiteralPath $Path -ErrorAction Stop
        $valueName = if ($Name -eq '(default)') { '' } else { $Name }
        return $key.GetValue($valueName,$null)
    } catch { return $null }
}
function SamePath([string]$Actual,[string]$Wanted) {
    return !!$Actual -and ($Actual.TrimEnd('\') -ieq $Wanted.TrimEnd('\'))
}
function AssertAbsent([string]$Hive,[string]$Folder,[string]$Programs) {
    Require (@(Products $Hive).Count -eq 0) "$Hive no registered Craft Anything product"
    Require (!(Test-Path -LiteralPath (Join-Path $Folder 'craft-anything.exe'))) "app removed: $Folder"
    Require (!(Test-Path -LiteralPath (Join-Path $Folder 'craft-anything-cli.exe'))) "CLI removed: $Folder"
    Require (!(Test-Path -LiteralPath (Join-Path $Programs 'Craft Anything.lnk'))) "$Hive shortcut removed"
    Require (!(RegValue "$Hive\Software\Craft Anything" 'InstallDir')) "$Hive InstallDir absent"
    foreach ($exe in 'craft-anything.exe','craft-anything-cli.exe') {
        Require (!(RegValue "$Hive\Software\Microsoft\Windows\CurrentVersion\App Paths\$exe" '(default)')) "$Hive App Paths absent: $exe"
    }
}
function AssertInstalled([string]$Hive,[string]$OtherHive,[string]$Folder,[string]$Programs,[string]$MsiVersion) {
    $products = @(Products $Hive)
    Require ($products.Count -eq 1) "$Hive exactly one registered product"
    Require ($products[0].DisplayVersion -eq $MsiVersion) "$Hive MSI version $MsiVersion"
    Require (@(Products $OtherHive).Count -eq 0) "$OtherHive no other-scope product"
    Require (SamePath (RegValue "$Hive\Software\Craft Anything" 'InstallDir') $Folder) "$Hive InstallDir retained: $Folder"
    Require (!(RegValue "$OtherHive\Software\Craft Anything" 'InstallDir')) "$OtherHive no InstallDir"
    Require (Test-Path -LiteralPath (Join-Path $Programs 'Craft Anything.lnk')) "$Hive Start menu shortcut exists"
    $expectedMachine = if ($Arch -eq 'arm64') { 0xAA64 } else { 0x8664 }
    foreach ($exe in 'craft-anything.exe','craft-anything-cli.exe') {
        $path = Join-Path $Folder $exe
        Require (Test-Path -LiteralPath $path -PathType Leaf) "installed $path"
        Require (SamePath (RegValue "$Hive\Software\Microsoft\Windows\CurrentVersion\App Paths\$exe" '(default)') $path) "$Hive App Paths matches $exe"
        Require (!(RegValue "$OtherHive\Software\Microsoft\Windows\CurrentVersion\App Paths\$exe" '(default)')) "$OtherHive no App Paths: $exe"
        $bytes = [IO.File]::ReadAllBytes($path)
        $pe = [BitConverter]::ToInt32($bytes,0x3c)
        Require ([BitConverter]::ToUInt16($bytes,$pe+4) -eq $expectedMachine) "$exe native PE machine $Arch"
    }
    $version = & (Join-Path $Folder 'craft-anything-cli.exe') --version 2>&1
    Require ($LASTEXITCODE -eq 0 -and (($version -join ' ') -match '0\.8\.0')) "actual CLI version: $($version -join ' ')"
}
function Msi([string]$Action,[string]$File,[string]$Label,[string[]]$Properties=@(),[int]$Expected=0) {
    $log = Join-Path $Logs "$Label.log"
    $args = @($Action,('"' + $File + '"'),'/qn','/norestart','/l*v',('"' + $log + '"')) + $Properties
    $process = Start-Process -FilePath "$env:SystemRoot\System32\msiexec.exe" -ArgumentList $args -Wait -PassThru
    Require ($process.ExitCode -eq $Expected) "MSI $Label exit $($process.ExitCode), expected $Expected"
    return
}
function Refused([string]$File,[string]$Label,[string[]]$Properties,[string]$Message) {
    Msi '/i' $File $Label $Properties 1603
    Require ((Get-Content -Raw -LiteralPath (Join-Path $Logs "$Label.log")) -match [regex]::Escape($Message)) "$Label expected refusal text"
}
function QuietRemove([string]$File) {
    if (Test-Path -LiteralPath $File) {
        $null = Start-Process -FilePath "$env:SystemRoot\System32\msiexec.exe" -ArgumentList @('/x',('"' + $File + '"'),'/qn','/norestart') -Wait -PassThru
    }
}
function TestScope {
    $current = Join-Path $Payload 'current.msi'
    $upgrade = Join-Path $Payload 'upgrade.msi'
    $userFolder = Join-Path $env:LOCALAPPDATA 'Programs\ArtCraft\Craft Anything'
    $userPrograms = [Environment]::GetFolderPath('Programs')
    $machineFolder = Join-Path $env:ProgramFiles 'ArtCraft\Craft Anything'
    $legacyFolder = Join-Path $env:ProgramFiles 'Craft Anything'
    $machinePrograms = [Environment]::GetFolderPath('CommonPrograms')
    $userProps = @('CRAFT_SCOPE=user','ALLUSERS=2','MSIINSTALLPERUSER=1')
    if ($Case -eq 'user-default') {
        AssertAbsent 'HKCU:' $userFolder $userPrograms
        Require (@(Products 'HKLM:').Count -eq 0) 'no machine install before user default'
        Msi '/i' $current 'user-default-install'
        AssertInstalled 'HKCU:' 'HKLM:' $userFolder $userPrograms '0.8.0'
        Msi '/x' $current 'user-default-uninstall'
        AssertAbsent 'HKCU:' $userFolder $userPrograms
    } elseif ($Case -eq 'user-explicit-upgrade') {
        $custom = Join-Path $env:LOCALAPPDATA 'Programs\ArtCraft\Validation Custom'
        AssertAbsent 'HKCU:' $custom $userPrograms
        Msi '/i' $current 'user-explicit-custom-install' ($userProps + @('INSTALLFOLDER="' + $custom + '"'))
        AssertInstalled 'HKCU:' 'HKLM:' $custom $userPrograms '0.8.0'
        Msi '/i' $upgrade 'user-default-upgrade'
        AssertInstalled 'HKCU:' 'HKLM:' $custom $userPrograms '0.8.1'
        Require (!(Test-Path -LiteralPath (Join-Path $userFolder 'craft-anything.exe'))) 'upgrade did not create default-folder second copy'
        Msi '/x' $upgrade 'user-upgrade-uninstall'
        AssertAbsent 'HKCU:' $custom $userPrograms
    } elseif ($Case -eq 'user-refuse-machine-existing') {
        Require (@(Products 'HKLM:').Count -eq 1) 'legacy machine install visible to standard user'
        $before = (Get-FileHash -LiteralPath (Join-Path $legacyFolder 'craft-anything.exe') -Algorithm SHA256).Hash
        Refused $current 'user-refuse-legacy-machine-default' @() 'already installed for everyone'
        Require ((Get-FileHash -LiteralPath (Join-Path $legacyFolder 'craft-anything.exe') -Algorithm SHA256).Hash -eq $before) 'legacy machine binary unchanged'
        Require (@(Products 'HKLM:').Count -eq 1) 'legacy machine product count unchanged'
        AssertAbsent 'HKCU:' $userFolder $userPrograms
    } else { throw "Unknown case $Case" }
}
if ($Case -ne 'controller') {
    Start-Transcript -Path (Join-Path $Logs 'transcript.txt') -Force
    $ok = $false
    try {
        $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        Require ($ExpectedSid -ne '' -and $sid -eq $ExpectedSid) "actual standard-user SID $sid"
        Require (!(IsAdmin)) 'standard-user token is not administrator'
        Require (![string]::IsNullOrWhiteSpace($env:LOCALAPPDATA) -and !(($env:LOCALAPPDATA) -match 'systemprofile')) "real user profile $env:LOCALAPPDATA"
        TestScope
        $ok = $true
        'PASS' | Set-Content -LiteralPath (Join-Path $Logs 'result.txt')
    } finally {
        if (!$ok) { QuietRemove (Join-Path $Payload 'upgrade.msi'); QuietRemove (Join-Path $Payload 'current.msi') }
        Stop-Transcript
    }
    exit 0
}
Require ($env:GITHUB_ACTIONS -eq 'true' -and $env:GITHUB_REPOSITORY -eq 'storytold/craft-anything' -and $env:GITHUB_REF -eq 'refs/heads/validation/2818-installer-native-matrix' -and $env:GITHUB_EVENT_NAME -eq 'workflow_dispatch') 'isolated validation workflow only'
Require (IsAdmin) 'controller has elevated administrator token'
$nativeArch = if ($Arch -eq 'arm64') { 12 } else { 9 }
$cpu = @(Get-CimInstance Win32_Processor)
Require ($cpu.Count -gt 0 -and @($cpu | Where-Object { $_.Architecture -ne $nativeArch }).Count -eq 0) "native Windows host architecture $Arch"
$manifest = Get-Content -Raw -LiteralPath (Join-Path $Payload 'manifest.json') | ConvertFrom-Json
Require ($manifest.source -eq $ExpectedSource -and $manifest.arch -eq $Arch -and $manifest.current_msi_version -eq '0.8.0' -and $manifest.upgrade_msi_version -eq '0.8.1' -and $manifest.payload_version -eq '0.8.0') 'exact artifact manifest'
foreach ($name in 'current','upgrade') {
    $f = Join-Path $Payload "$name.msi"
    Require ((Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash -eq $manifest.$name) "$name exact artifact SHA256"
    Require ((Get-AuthenticodeSignature -FilePath $f).Status -eq 'NotSigned') "$name unsigned"
}
$oldDigest = if ($Arch -eq 'arm64') { '81705e01bfd53cad8c63d9f719692cca619bc7bb6f323a93f30de48973362b5e' } else { '784de4d52b859c7f7750c361ee7fe3290527e8b24092f38738c11361edd926fe' }
$legacy = Join-Path $Payload 'legacy.msi'
Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/storytold/craft-anything/releases/download/v0.7.0/craft-anything-0.7.0-windows-$Arch.msi" -OutFile $legacy
Require ((Get-FileHash -LiteralPath $legacy -Algorithm SHA256).Hash -ieq $oldDigest) 'exact published 0.7.0 migration MSI SHA256'
$current = Join-Path $Payload 'current.msi'
$upgrade = Join-Path $Payload 'upgrade.msi'
$machineFolder = Join-Path $env:ProgramFiles 'ArtCraft\Craft Anything'
$legacyFolder = Join-Path $env:ProgramFiles 'Craft Anything'
$userFolder = Join-Path $env:LOCALAPPDATA 'Programs\ArtCraft\Craft Anything'
$machinePrograms = [Environment]::GetFolderPath('CommonPrograms')
$userPrograms = [Environment]::GetFolderPath('Programs')
AssertAbsent 'HKLM:' $machineFolder $machinePrograms
AssertAbsent 'HKLM:' $legacyFolder $machinePrograms
AssertAbsent 'HKCU:' $userFolder $userPrograms
$machineProps = @('ALLUSERS=1')
$userProps = @('CRAFT_SCOPE=user','ALLUSERS=2','MSIINSTALLPERUSER=1')
$account = 'CraftVal' + ([Guid]::NewGuid().ToString('N').Substring(0,8))
$work = Join-Path $env:PUBLIC ('CraftValidation-' + [Guid]::NewGuid().ToString('N'))
$created = $false
$sid = ''
function RunUser([string]$Which) {
    $out = Join-Path $work $Which
    New-Item -ItemType Directory -Path $out | Out-Null
    & icacls.exe $out /grant ("*" + $sid + ":(OI)(CI)M") | Out-Null
    Require ($LASTEXITCODE -eq 0) 'standard-user logs ACL'
    $script = Join-Path $work 'harness.ps1'
    $childArgs = @('-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',('"' + $script + '"'),'-Arch',$Arch,'-Payload',('"' + $work + '"'),'-Logs',('"' + $out + '"'),'-ExpectedSource',$ExpectedSource,'-Case',$Which,'-ExpectedSid',$sid)
    $p = Start-Process -FilePath "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -Credential $credential -LoadUserProfile -ArgumentList $childArgs -Wait -PassThru
    Copy-Item -LiteralPath $out -Destination $Logs -Recurse -Force
    Require ($p.ExitCode -eq 0 -and (Test-Path -LiteralPath (Join-Path $out 'result.txt')) -and (Get-Content -Raw -LiteralPath (Join-Path $out 'result.txt')).Trim() -eq 'PASS') "standard-user case $Which"
}
Start-Transcript -Path (Join-Path $Logs 'controller.txt') -Force
try {
    $password = ConvertTo-SecureString ('A!9z_' + [Guid]::NewGuid().ToString('N') + 'x!') -AsPlainText -Force
    $user = New-LocalUser -Name $account -Password $password -Description 'Ephemeral installer validation' -AccountNeverExpires
    $created = $true
    $sid = $user.SID.Value
    $users = Get-LocalGroup -SID 'S-1-5-32-545'
    if (!(Get-LocalGroupMember -Group $users | Where-Object { $_.SID.Value -eq $sid })) { Add-LocalGroupMember -Group $users -Member $user }
    $admins = Get-LocalGroup -SID 'S-1-5-32-544'
    Require (!(Get-LocalGroupMember -Group $admins | Where-Object { $_.SID.Value -eq $sid })) 'test account not in Administrators'
    $credential = [PSCredential]::new("$env:COMPUTERNAME\$account",$password)
    New-Item -ItemType Directory -Path $work | Out-Null
    & icacls.exe $work /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' ("*" + $sid + ":(OI)(CI)RX") | Out-Null
    Require ($LASTEXITCODE -eq 0) 'restricted test payload ACL'
    Copy-Item -LiteralPath $PSCommandPath -Destination (Join-Path $work 'harness.ps1')
    Copy-Item -LiteralPath $current,$upgrade -Destination $work
    Require ((Get-FileHash -LiteralPath (Join-Path $work 'current.msi') -Algorithm SHA256).Hash -eq $manifest.current) 'standard-user payload current exact SHA256'
    Require ((Get-FileHash -LiteralPath (Join-Path $work 'upgrade.msi') -Algorithm SHA256).Hash -eq $manifest.upgrade) 'standard-user payload upgrade exact SHA256'
    RunUser 'user-default'
    RunUser 'user-explicit-upgrade'
    # Explicit machine fresh install and update, with one registered product in each step.
    Msi '/i' $current 'machine-fresh' $machineProps
    AssertInstalled 'HKLM:' 'HKCU:' $machineFolder $machinePrograms '0.8.0'
    Msi '/i' $upgrade 'machine-upgrade' $machineProps
    AssertInstalled 'HKLM:' 'HKCU:' $machineFolder $machinePrograms '0.8.1'
    Msi '/x' $upgrade 'machine-uninstall'
    AssertAbsent 'HKLM:' $machineFolder $machinePrograms
    # Migration of the actual older published per-machine MSI, preserving its legacy directory.
    Msi '/i' $legacy 'legacy-machine-install' $machineProps
    Require (Test-Path -LiteralPath (Join-Path $legacyFolder 'craft-anything.exe')) 'actual old MSI in legacy folder'
    Require (@(Products 'HKLM:').Count -eq 1) 'one legacy machine product'
    RunUser 'user-refuse-machine-existing'
    $priorHash = (Get-FileHash -LiteralPath (Join-Path $legacyFolder 'craft-anything.exe') -Algorithm SHA256).Hash
    Refused $current 'controller-default-refused-legacy' @() 'already installed for everyone'
    Require ((Get-FileHash -LiteralPath (Join-Path $legacyFolder 'craft-anything.exe') -Algorithm SHA256).Hash -eq $priorHash) 'legacy unchanged after refused default'
    Msi '/i' $current 'legacy-explicit-machine-upgrade' $machineProps
    AssertInstalled 'HKLM:' 'HKCU:' $legacyFolder $machinePrograms '0.8.0'
    Require (!(Test-Path -LiteralPath (Join-Path $machineFolder 'craft-anything.exe'))) 'legacy upgrade did not create new-folder second copy'
    Msi '/x' $current 'legacy-upgrade-uninstall'
    AssertAbsent 'HKLM:' $legacyFolder $machinePrograms
    # Same administrator account, explicit per-user context: cross-scope refusal sees this account's HKCU.
    Msi '/i' $current 'same-account-per-user' $userProps
    AssertInstalled 'HKCU:' 'HKLM:' $userFolder $userPrograms '0.8.0'
    $priorHash = (Get-FileHash -LiteralPath (Join-Path $userFolder 'craft-anything.exe') -Algorithm SHA256).Hash
    Refused $upgrade 'same-account-refuse-machine' $machineProps 'already installed for your account'
    Require ((Get-FileHash -LiteralPath (Join-Path $userFolder 'craft-anything.exe') -Algorithm SHA256).Hash -eq $priorHash) 'per-user binary unchanged after refused machine'
    AssertInstalled 'HKCU:' 'HKLM:' $userFolder $userPrograms '0.8.0'
    Msi '/x' $current 'same-account-user-uninstall'
    AssertAbsent 'HKCU:' $userFolder $userPrograms
    AssertAbsent 'HKLM:' $machineFolder $machinePrograms
    Write-Output 'AUTOMATED NATIVE MSI MATRIX PASSED. Interactive wizard/UAC choice and physical GUI launch: NOT CHECKED; require separate operator acceptance if mandatory.'
    if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY "Automated native MSI matrix: $Arch PASS. Interactive wizard/UAC choice and physical GUI launch: NOT CHECKED." }
} finally {
    # Best-effort product removal in controller context; successful cases already required clean state.
    QuietRemove $upgrade
    QuietRemove $current
    QuietRemove $legacy
    if ($created) {
        Remove-LocalUser -Name $account -ErrorAction Stop
        Require (!(Get-LocalUser -Name $account -ErrorAction SilentlyContinue)) 'ephemeral test account removed'
    }
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
    Stop-Transcript
}
