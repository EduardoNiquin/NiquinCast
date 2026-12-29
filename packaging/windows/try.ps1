# Installs one installer for the user who runs this, updates it with another,
# uninstalls that, and looks each time at what is there. For a machine that can
# be thrown away, as that of CI is: a NiquinCast that is installed would be
# replaced and removed.
param(
    [Parameter(Mandatory)] [string] $Earlier,
    # Made by another run of `cargo xtask package`, of the same version or a
    # later one: Windows takes the very same file for a repair.
    [Parameter(Mandatory)] [string] $Installer
)

$ErrorActionPreference = 'Stop'
$Earlier, $Installer = (Resolve-Path $Earlier, $Installer).Path
$directory = "$env:LOCALAPPDATA\Programs\NiquinCast"
$entry = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\NiquinCast.lnk"
# Where Windows keeps its list of installed programs: for a user, and for all.
$lists = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
# Stands for the identity, the paired machines and the settings.
$kept = "$env:LOCALAPPDATA\NiquinCast\data\kept-by-the-user"
# The programs that Windows starts when this user logs in.
$atLogin = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

function Confirm-That([bool] $Holds, [string] $What) {
    if (-not $Holds) { throw "not so: $What" }
    Write-Output "ok: $What"
}

function Invoke-Installer([string] $What, [string] $File) {
    $log = Join-Path $env:TEMP 'niquincast-installer.log'
    # As the user alone would have it: nothing is asked, nor could it be.
    $ended = Start-Process msiexec.exe -Wait -PassThru `
        -ArgumentList $What, "`"$File`"", '/qn', '/norestart', '/l*v', "`"$log`""
    if ($ended.ExitCode -ne 0) {
        Get-Content $log -Tail 100
        throw "msiexec $What $File ended with $($ended.ExitCode)"
    }
}

function Confirm-Installed {
    $files = (Get-ChildItem $directory).Name | Sort-Object
    $expected = 'cast-client.exe', 'cast-host.exe', 'LICENSE.txt', 'niquincast.exe',
        'THIRD-PARTY-LICENCES.txt', 'vcruntime140.dll' | Sort-Object
    Confirm-That (-not (Compare-Object $files $expected)) "the directory has $files"
    $target = (New-Object -ComObject WScript.Shell).CreateShortcut($entry).TargetPath
    Confirm-That ($target -eq "$directory\niquincast.exe") "the menu starts $target"
    # A list that nothing was ever put in is not there at all.
    $listed = @(Get-ItemProperty $lists -ErrorAction SilentlyContinue |
            Where-Object DisplayName -EQ 'NiquinCast')
    Confirm-That ($listed.Count -eq 1) `
        "it is listed once, as version $($listed.DisplayVersion), in $($listed.PSParentPath)"
}

New-Item -Force $kept | Out-Null

Invoke-Installer '/i' $Earlier
Confirm-Installed
foreach ($program in 'cast-host', 'cast-client') {
    & "$directory\$program.exe" check
    Confirm-That ($LASTEXITCODE -eq 0) "$program starts"
}
foreach ($program in 'cast-host', 'cast-client', 'niquincast') {
    $about = (Get-Item "$directory\$program.exe").VersionInfo
    Confirm-That ($about.ProductName -eq 'NiquinCast') `
        "Windows calls $program '$($about.FileDescription)', version $($about.FileVersion)"
}

function Test-AtLogin {
    $null -ne (Get-ItemProperty $atLogin -Name NiquinCast -ErrorAction SilentlyContinue)
}
# As the window writes it when its user wants that.
if (-not (Test-Path $atLogin)) { New-Item -Force $atLogin | Out-Null }
Set-ItemProperty $atLogin -Name NiquinCast -Value "`"$directory\niquincast.exe`" --allow-access"

Invoke-Installer '/i' $Installer
Confirm-Installed
Confirm-That (Test-Path $kept) 'an update leaves what the programs keep'
Confirm-That (Test-AtLogin) 'an update leaves it in the list of what starts at login'

Invoke-Installer '/x' $Installer
Confirm-That (-not (Test-Path $directory)) 'the programs are gone'
Confirm-That (-not (Test-Path $entry)) 'the entry of the menu is gone'
Confirm-That (-not (Test-AtLogin)) 'nothing of it starts at login any more'
Confirm-That (Test-Path $kept) 'uninstalling leaves what the programs keep'
