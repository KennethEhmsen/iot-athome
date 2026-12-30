# tools/iot-athome.ps1 - start and stop IoT-AtHome on Windows with one click.
#
#   .\tools\iot-athome.ps1 install   # puts "Start IoT-AtHome" and
#                                    # "Stop IoT-AtHome" on the desktop
#                                    # and in the Start menu
#   .\tools\iot-athome.ps1 start     # brokers, login, services, panel, browser
#   .\tools\iot-athome.ps1 stop
#   .\tools\iot-athome.ps1 status
#
# It runs the same steps as "Getting started" in README.md and assumes they
# have been done once: certificates minted, services built, panel installed.
# Starting twice is harmless: whatever already runs is left alone.
#
# Keep this file ASCII: Windows PowerShell 5.1 misreads UTF-8 without a BOM.

[CmdletBinding()]
param(
    [Parameter(Mandatory, Position = 0)]
    [ValidateSet("install", "start", "stop", "status")]
    [string]$Action,
    # Do not open the browser.
    [switch]$NoBrowser,
    # Keep the window open after an error. The shortcuts use it.
    [switch]$PauseOnError
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo

# --- what is started ---

# Compose services the panel needs. Services behind a compose profile that
# deploy/compose/.env turns on (tools/lan.sh does) are added to them.
$composeServices = @("nats", "mosquitto", "keycloak")
# Address the browser opens.
$panelUrl = "http://127.0.0.1:5173"

$composeFile = "deploy/compose/dev-stack.yml"
$services = @("iot-registry", "iot-gateway", "iot-plugin-host", "iot-automation")
$gatewayHealth = "http://127.0.0.1:8081/healthz"
$panelPort = 5173

# A terminal opened before `setx` does not have the variable yet.
if (-not $env:IOT_KEYCLOAK_PORT) {
    $env:IOT_KEYCLOAK_PORT = [Environment]::GetEnvironmentVariable("IOT_KEYCLOAK_PORT", "User")
}
$keycloakPort = if ($env:IOT_KEYCLOAK_PORT) { [int]$env:IOT_KEYCLOAK_PORT } else { 8080 }
$realmUrl = "http://localhost:$keycloakPort/realms/iotathome"

# --- helpers ---

function Write-Step([string]$Text) { Write-Host "- $Text" }

function Test-Docker {
    # Windows PowerShell turns a program's stderr into an error under "Stop".
    $ErrorActionPreference = "Continue"
    docker info *> $null
    $LASTEXITCODE -eq 0
}

function Invoke-Compose([string[]]$Arguments) {
    $ErrorActionPreference = "Continue"
    docker compose -f $composeFile @Arguments
    if ($LASTEXITCODE -ne 0) { throw "docker compose $($Arguments -join ' ') failed." }
}

function Get-ComposeServices {
    $ErrorActionPreference = "Continue"
    $json = docker compose -f $composeFile config --format json 2>$null | Out-String
    if ($LASTEXITCODE -ne 0) { throw "docker compose cannot read $composeFile or deploy\compose\.env" }
    $extra = ($json | ConvertFrom-Json).services.PSObject.Properties |
        Where-Object { $_.Value.PSObject.Properties["profiles"] } | ForEach-Object Name
    # The panel for phones is behind Envoy, which has no profile itself.
    if ($extra -contains "panel") { $extra = @($extra) + "envoy" }
    @($composeServices) + @($extra) | Where-Object { $_ } | Select-Object -Unique
}

function Get-GitBash {
    # Not `bash` from PATH: on Windows that is usually WSL.
    $git = Get-Command git -ErrorAction SilentlyContinue
    if ($git) {
        $bash = Join-Path (Split-Path -Parent (Split-Path -Parent $git.Source)) "bin\bash.exe"
        if (Test-Path $bash) { return $bash }
    }
    $bash = Join-Path $env:ProgramFiles "Git\bin\bash.exe"
    if (Test-Path $bash) { return $bash }
    throw "Git Bash was not found. Install Git for Windows."
}

function Test-Url([string]$Url) {
    # Not Invoke-WebRequest: in 5.1 it can hang on a port Docker publishes.
    $ErrorActionPreference = "Continue"
    (curl.exe --silent --noproxy "*" --max-time 3 --output NUL --write-out "%{http_code}" $Url) -eq "200"
}

function Wait-Until([scriptblock]$Condition, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 500
    } while ((Get-Date) -lt $deadline)
    $false
}

function Get-PortOwner([int]$Port) {
    $connection = Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($connection) {
        Get-CimInstance Win32_Process -Filter "ProcessId = $($connection.OwningProcess)"
    }
}

# This checkout's panel, whoever started it. Never another program on the port.
function Test-IsPanel($Process) {
    $Process -and $Process.Name -eq "node.exe" -and
        $Process.CommandLine -like "*vite*" -and
        $Process.CommandLine.Replace("/", "\").IndexOf("$repo\panel\", [StringComparison]::OrdinalIgnoreCase) -ge 0
}

function Get-RunningServices {
    @(Get-Process $services -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Name -Unique)
}

# --- actions ---

function Start-Docker {
    if (Test-Docker) { return }
    $desktop = Join-Path $env:ProgramFiles "Docker\Docker\Docker Desktop.exe"
    if (-not (Test-Path $desktop)) { throw "Docker is not running. Start it and try again." }
    Write-Step "Starting Docker Desktop. This can take a few minutes."
    Start-Process $desktop
    if (-not (Wait-Until { Test-Docker } 300)) { throw "Docker did not start within 5 minutes." }
}

function Start-Brokers {
    # Docker may start Keycloak without its port, and without an error, when
    # another program has it.
    $owner = Get-PortOwner $keycloakPort
    if ($owner -and $owner.Name -notmatch "docker|wslrelay") {
        throw "Port $keycloakPort is used by $($owner.Name), so the login cannot start. " +
            "Choose a free port with: setx IOT_KEYCLOAK_PORT 8180"
    }
    $wanted = @(Get-ComposeServices)
    Write-Step "Starting $($wanted -join ', ')"
    Invoke-Compose (@("up", "-d") + $wanted)
    Write-Step "Waiting for the login"
    if (-not (Wait-Until { Test-Url $realmUrl } 180)) {
        throw "The login did not answer on port $keycloakPort. See: docker logs iot-keycloak"
    }
}

function Start-Services {
    $running = Get-RunningServices
    if ($running.Count -eq $services.Count -and (Test-Url $gatewayHealth)) {
        Write-Step "The services already run"
        return
    }
    if ($running.Count -gt 0) { Stop-Services }

    Write-Step "Starting the services"
    # A hidden console of their own, so that they outlive this window.
    $process = Start-Process (Get-GitBash) -WindowStyle Hidden -PassThru -WorkingDirectory $repo `
        -ArgumentList '-lc "bash tools/run-dev.sh > var/run-dev.log 2>&1"'
    $null = $process.Handle   # without this, ExitCode stays empty in 5.1
    # Not `Start-Process -Wait`, which also waits for the services.
    if (-not $process.WaitForExit(60000)) { throw "run-dev.sh did not finish. See var\run-dev.log" }
    if ($process.ExitCode -ne 0) { throw "The services did not start. See var\run-dev.log" }
    if (-not (Wait-Until { Test-Url $gatewayHealth } 60)) {
        throw "The gateway did not answer. See var\iot-gateway.log"
    }
    $missing = @($services | Where-Object { (Get-RunningServices) -notcontains $_ })
    if ($missing.Count -gt 0) { throw "Stopped right after the start: $($missing -join ', '). See var\$($missing[0]).log" }
}

function Start-Panel {
    $owner = Get-PortOwner $panelPort
    if (Test-IsPanel $owner) {
        Write-Step "The panel already runs"
        return
    }
    if ($owner) { throw "Port $panelPort is used by $($owner.Name), so the panel cannot start." }

    Write-Step "Starting the panel"
    # Vite itself and not `pnpm dev`, so that there is one process to stop.
    # The redirect is cmd's: with Start-Process's own, the panel would hold on to
    # this script's output, and a program that runs the script would wait forever.
    Start-Process cmd.exe -WindowStyle Hidden -WorkingDirectory "$repo\panel" `
        -ArgumentList "/d /s /c `"node `"$repo\panel\node_modules\vite\bin\vite.js`" > `"$repo\var\panel.log`" 2>&1`""
    if (-not (Wait-Until { Test-Url "http://127.0.0.1:$panelPort" } 60)) {
        throw "The panel did not start. See var\panel.log"
    }
}

function Start-All {
    foreach ($needed in @(
            @("tools\devcerts\generated\keycloak\keycloak.env", "bash tools/devcerts/mint.sh"),
            @("target\release\iot-gateway.exe", "cargo build --release"),
            @("panel\node_modules\vite\bin\vite.js", "pnpm -C panel install"))) {
        if (-not (Test-Path $needed[0])) { throw "$($needed[0]) is missing. Run this once: $($needed[1])" }
    }
    $null = New-Item -ItemType Directory -Force var

    Start-Docker
    Start-Brokers
    Start-Services
    Start-Panel
    Write-Host ""
    Write-Host "IoT-AtHome is running: $panelUrl"
    Write-Host "Sign in as 'user'. The first password is IOT_DEV_PASSWORD in"
    Write-Host "tools\devcerts\generated\keycloak\keycloak.env"
    if (-not $NoBrowser) { Start-Process $panelUrl }
}

function Stop-Services {
    Write-Step "Stopping the services"
    & (Get-GitBash) -lc "bash tools/stop-dev.sh" | Out-Null
}

function Stop-All {
    $owner = Get-PortOwner $panelPort
    if (Test-IsPanel $owner) {
        Write-Step "Stopping the panel"
        Stop-Process -Id $owner.ProcessId -Force
    }
    if (Get-RunningServices) { Stop-Services }
    if (Test-Docker) {
        $wanted = @(Get-ComposeServices)
        Write-Step "Stopping $($wanted -join ', ')"
        Invoke-Compose (@("stop") + $wanted)
    }
    Write-Host ""
    Write-Host "IoT-AtHome is stopped. Docker itself keeps running."
}

function Show-Status {
    $running = Get-RunningServices
    [pscustomobject]@{
        Login    = Test-Url $realmUrl
        Gateway  = Test-Url $gatewayHealth
        Services = "$($running.Count) of $($services.Count)"
        Panel    = [bool](Test-IsPanel (Get-PortOwner $panelPort))
    } | Format-List
}

function Install-Shortcuts {
    # An .ico is a 22-byte header followed by the PNG.
    $null = New-Item -ItemType Directory -Force var
    $png = [IO.File]::ReadAllBytes("$repo\panel\public\icon-any-192.png")
    $header = [byte[]](0, 0, 1, 0, 1, 0, 192, 192, 0, 0, 1, 0, 32, 0) +
        [BitConverter]::GetBytes([uint32]$png.Length) + [BitConverter]::GetBytes([uint32]22)
    $icon = "$repo\var\iot-athome.ico"
    [IO.File]::WriteAllBytes($icon, [byte[]]($header + $png))

    $shell = New-Object -ComObject WScript.Shell
    $failed = @()
    foreach ($place in "Desktop", "Programs") {
        $folder = [Environment]::GetFolderPath($place)
        foreach ($verb in "Start", "Stop") {
            $path = Join-Path $folder "$verb IoT-AtHome.lnk"
            $shortcut = $shell.CreateShortcut($path)
            $shortcut.TargetPath = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
            $shortcut.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" $($verb.ToLower()) -PauseOnError"
            $shortcut.WorkingDirectory = $repo
            $shortcut.IconLocation = $icon
            $shortcut.Description = "$verb IoT-AtHome"
            try {
                $shortcut.Save()
                Write-Host "Created $path"
            } catch {
                $failed += $path
                # A full drive leaves an empty file, which looks like a shortcut.
                if ((Test-Path $path) -and (Get-Item $path).Length -eq 0) { Remove-Item $path }
            }
        }
    }
    if ($failed) { throw "Could not write $($failed -join ' and '). Is the drive full?" }
}

try {
    switch ($Action) {
        "install" { Install-Shortcuts }
        "start" { Start-All }
        "stop" { Stop-All }
        "status" { Show-Status }
    }
} catch {
    Write-Host ""
    Write-Host "ERROR: $($_.Exception.Message)" -ForegroundColor Red
    if ($PauseOnError) { $null = Read-Host "Press Enter to close" }
    exit 1
}
