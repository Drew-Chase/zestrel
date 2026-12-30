# Installs, updates and removes Zestrel in every way it can be done. Needs an admin and a computer without Zestrel.
$ErrorActionPreference = "Stop"
# Started from a newer PowerShell, this one inherits module folders it can't use, and lacks commands such as Get-FileHash.
$env:PSModulePath = [Environment]::GetEnvironmentVariable("PSModulePath", "Machine")
$Installed = "$env:ProgramFiles\Zestrel"
$Shortcut = "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Zestrel.lnk"
$Policies = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System"
$Work = Join-Path $env:TEMP "zestrel-installer-test"
$Address = "http://127.0.0.1:18765"
$Setup = (Get-Item dist\*-setup.exe).FullName
$Msi = (Get-Item dist\*-setup.msi).FullName

function Assert($Condition, $Message) { if (-not $Condition) { throw $Message } }

function Run($Program, $Arguments) {
    $process = Start-Process -FilePath $Program -ArgumentList $Arguments -PassThru
    if (-not $process.WaitForExit(180000)) { throw "$Program didn't end" }
    $process.ExitCode
}

function WaitFor($Message, [scriptblock]$Condition) {
    foreach ($i in 1..180) {
        if (& $Condition) { return }
        Start-Sleep -Milliseconds 500
    }
    if (Test-Path "$Installed\update\service.log") { Get-Content "$Installed\update\service*.log" }
    throw $Message
}

function IsRunning { (Get-Service Zestrel -ErrorAction SilentlyContinue).Status -eq "Running" }

function AssertInstalled($By) {
    Assert (Test-Path "$Installed\zestrel.exe") "$By installed no program"
    Assert (Test-Path "$Installed\zestrel_host.exe") "$By installed no system host"
    Assert (Test-Path $Shortcut) "$By made no shortcut in the start menu"
    Assert ((Get-ItemProperty HKLM:\Software\Zestrel).InstalledBy -eq $By) "$By didn't leave its name"
    WaitFor "the service of $By doesn't run" { IsRunning }
    Assert ((Get-CimInstance Win32_Service -Filter "Name='Zestrel'").StartMode -eq "Auto") "$By's service doesn't start by itself"
}

# As if an admin had allowed the system host, on a computer that didn't let services press Ctrl+Alt+Del.
function AllowHost {
    New-Item HKLM:\Software\Zestrel\Host -Force | Out-Null
    New-ItemProperty HKLM:\Software\Zestrel\Host -Name AttentionBefore -PropertyType DWord -Value 0 -Force | Out-Null
    New-ItemProperty $Policies -Name SoftwareSASGeneration -PropertyType DWord -Value 1 -Force | Out-Null
}

function AssertHostForgotten($By) {
    Assert ((Get-ItemProperty $Policies).SoftwareSASGeneration -eq 0) "$By left Ctrl+Alt+Del to services"
}

function AssertRemoved($By) {
    WaitFor "$By left something behind" {
        -not (Test-Path "$Installed\zestrel.exe") -and -not (Test-Path $Shortcut) -and
        -not (Get-Service Zestrel -ErrorAction SilentlyContinue) -and -not (Test-Path HKLM:\Software\Zestrel)
    }
}

# Lets the real service find, check and install a release that is signed with a key of this test. Only development
# builds of the service can be told to look for releases elsewhere, so one takes its place, and the update replaces it.
function TestUpdate($By, $Installer, $Name) {
    $files = Join-Path $Work $By
    New-Item -ItemType Directory $files | Out-Null
    Copy-Item $Installer (Join-Path $files $Name)
    cargo run --quiet --package packager -- new-key "$Work\$By.pub" "$Work\$By.key"
    $env:UPDATE_SIGNING_KEY = (Get-Content "$Work\$By.key").Split("=")[1]
    cargo run --quiet --package packager -- sign $files "$Work\$By.pub"
    Assert ($LASTEXITCODE -eq 0) "the test's release wasn't signed"
    $env:UPDATE_SIGNING_KEY = $null

    $server = Start-Job -ArgumentList $files, $Address {
        param($files, $address)
        $listener = [Net.HttpListener]::new()
        $listener.Prefixes.Add("$address/")
        $listener.Start()
        while ($true) {
            $context = $listener.GetContext()
            $bytes = [IO.File]::ReadAllBytes((Join-Path $files $context.Request.Url.AbsolutePath.TrimStart("/")))
            $context.Response.ContentLength64 = $bytes.Length
            $context.Response.OutputStream.Write($bytes, 0, $bytes.Length)
            $context.Response.Close()
        }
    }
    Stop-Service Zestrel
    $service = "HKLM:\SYSTEM\CurrentControlSet\Services\Zestrel"
    $public = (Get-Content "$Work\$By.pub").Trim()
    New-ItemProperty $service -Name Environment -PropertyType MultiString -Force `
        -Value "ZESTREL_UPDATES=$Address", "ZESTREL_UPDATE_KEY=$public" | Out-Null
    Copy-Item target\debug\zestrel_service.exe "$Installed\zestrel_service.exe" -Force
    $old = (Get-FileHash "$Installed\zestrel_service.exe").Hash
    Start-Service Zestrel
    $process = (Get-CimInstance Win32_Service -Filter "Name='Zestrel'").ProcessId
    sc.exe control Zestrel 200 | Out-Null
    WaitFor "the service didn't update what $By installed" {
        (Test-Path "$Installed\zestrel_service.exe") -and (IsRunning) -and
        (Get-FileHash "$Installed\zestrel_service.exe" -ErrorAction SilentlyContinue).Hash -ne $old -and
        (Get-CimInstance Win32_Service -Filter "Name='Zestrel'").ProcessId -ne $process
    }
    Stop-Job $server
    Remove-Job $server
    AssertInstalled $By
    Write-Host "The service updated what $By installed"
}

Assert (-not (Test-Path $Installed)) "Zestrel is installed on this computer. This test would remove it"
if (Test-Path $Work) { Remove-Item $Work -Recurse }
New-Item -ItemType Directory $Work | Out-Null

Assert ((Run $Setup "/S") -eq 0) "setup.exe failed"
AssertInstalled "setup"
Assert ((& "$Installed\zestrel.exe" --version | Out-String) -ne $null) "the program doesn't start"
Assert ((Run msiexec "/i `"$Msi`" /qn /norestart") -ne 0) "the .msi installed over setup.exe"
AllowHost
TestUpdate "setup" $Setup "zestrel-v999.0.0-windows-x86_64-setup.exe"
Assert (Test-Path HKLM:\Software\Zestrel\Host) "an update forgot the system host"
Assert ((Run "$Installed\uninstall.exe" "/S") -eq 0) "uninstall.exe failed"
AssertRemoved "setup"
AssertHostForgotten "setup"
Write-Host "setup.exe installs, updates and removes"

Assert ((Run msiexec "/i `"$Msi`" /qn /norestart /l*v `"$Work\install.log`"") -eq 0) "the .msi failed"
AssertInstalled "msi"
Assert ((Run $Setup "/S") -ne 0) "setup.exe installed over the .msi"
AllowHost
cargo run --quiet --package packager -- msi "$Work\newer.msi"
TestUpdate "msi" "$Work\newer.msi" "zestrel-v999.0.0-windows-x86_64-setup.msi"
Assert (Test-Path HKLM:\Software\Zestrel\Host) "an update forgot the system host"
Assert ((Run msiexec "/x `"$Work\newer.msi`" /qn /norestart") -eq 0) "the .msi couldn't be removed"
AssertRemoved "msi"
AssertHostForgotten "msi"
Write-Host "The .msi installs, updates and removes"
