[CmdletBinding()]
param(
    [ValidateSet("integration/natural-terrain-vegetation-wip", "main")]
    [string]$TargetRef = "integration/natural-terrain-vegetation-wip",
    [ValidateRange(5, 240)]
    [int]$TimeoutMinutes = 240,
    [ValidateRange(1, 15)]
    [int]$QueueTimeoutMinutes = 5
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Repository = "hashin8548-dev/25124"
$ExpectedLogin = "hashin8548-dev"
$RunnerDistro = "25124-JIT"
$WorkflowFile = "25124-local-jit.yml"
$RunnerLabel = "25124-jit"
$RequestId = [Guid]::NewGuid().ToString("N").Substring(0, 12)
$RunnerName = "acer-25124-$RequestId"
$DisplayTitle = "25124 ACER JIT / $RequestId"
$LogRoot = Join-Path $env:LOCALAPPDATA "25124-JIT\logs"
$RequestRoot = Join-Path $env:TEMP "25124-jit-$RequestId"
$RunnerStdout = Join-Path $LogRoot "$RequestId-runner.stdout.log"
$RunnerStderr = Join-Path $LogRoot "$RequestId-runner.stderr.log"

$runnerId = $null
$runnerProcess = $null
$runId = $null
$runUrl = $null
$runConclusion = $null
$jitConfig = $null
$completed = $false
$cleanupRequired = $false

function Invoke-GhJson {
    param([Parameter(Mandatory)][string[]]$Arguments)

    $output = & gh @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "GitHub CLI request failed: $($output -join ' ')"
    }
    $jsonText = $output -join [Environment]::NewLine
    if ([string]::IsNullOrWhiteSpace($jsonText)) {
        return $null
    }
    return ($jsonText | ConvertFrom-Json)
}

function Invoke-GhNoOutput {
    param([Parameter(Mandatory)][string[]]$Arguments)

    $output = & gh @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "GitHub CLI request failed: $($output -join ' ')"
    }
}

function Invoke-WslRoot {
    param([Parameter(Mandatory)][string]$Command)

    & wsl.exe -d $RunnerDistro -u root -- bash -lc $Command
    if ($LASTEXITCODE -ne 0) {
        throw "Isolated WSL root maintenance failed (exit $LASTEXITCODE)."
    }
}

function Write-JitConfigToWsl {
    param([Parameter(Mandatory)][string]$Config)

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = Join-Path $env:WINDIR "System32\wsl.exe"
    $psi.Arguments = '-d 25124-JIT -u root -- bash -lc "install -o runner -g runner -m 600 /dev/stdin /home/runner/.jitconfig"'
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.CreateNoWindow = $true
    $process = New-Object System.Diagnostics.Process
    $process.StartInfo = $psi
    if (-not $process.Start()) {
        throw "Could not start the protected WSL JIT-config transfer."
    }
    $process.StandardInput.WriteLine($Config)
    $process.StandardInput.Close()
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) {
        throw "Could not place the one-time JIT configuration in the isolated runner home."
    }
}

function Get-RepositoryRunners {
    $result = Invoke-GhJson @("api", "repos/$Repository/actions/runners?per_page=100")
    return @($result.runners)
}

function Remove-LocalJobState {
    # The Linux account has no sudo and the distro has no Windows drive/interop access.
    # Root kills any detached job child, clears one-job credentials and work/home state,
    # while retaining root-owned runner binaries and the preinstalled toolchain.
    $cleanup = "set +e; pkill -KILL -u runner 2>/dev/null || true; rm -f /home/runner/.jitconfig; find /opt/actions-runner -mindepth 1 -maxdepth 1 ! -user root -exec rm -rf -- {} +; rm -rf /opt/actions-runner/_work /opt/actions-runner/_diag /opt/actions-runner/_temp; install -d -o runner -g runner -m 0700 /opt/actions-runner/_work /opt/actions-runner/_diag /opt/actions-runner/_temp; rm -rf /home/runner; install -d -o runner -g runner -m 0700 /home/runner; cp -a /etc/skel/. /home/runner/ 2>/dev/null || true; chown -R runner:runner /home/runner; rm -rf /tmp/* /var/tmp/*; sync"
    Invoke-WslRoot -Command $cleanup
}

try {
    if (-not (Get-Command gh.exe -ErrorAction SilentlyContinue)) {
        throw "GitHub CLI (gh) is required. Authenticate it as $ExpectedLogin first."
    }
    if (-not (Get-Command wsl.exe -ErrorAction SilentlyContinue)) {
        throw "Windows Subsystem for Linux (WSL2) is required."
    }

    $login = (& gh api user --jq .login 2>&1 | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $login -ne $ExpectedLogin) {
        throw "The active GitHub CLI identity must be $ExpectedLogin; observed '$login'."
    }

    # WSL2 and the Cargo compiler share the host's physical memory. Refuse to
    # register a JIT runner while the host is under pressure; never kill user apps.
    $osMemory = Get-CimInstance Win32_OperatingSystem
    $perfMemory = Get-CimInstance Win32_PerfFormattedData_PerfOS_Memory
    $availableMiB = [math]::Max(
        [double]$perfMemory.AvailableMBytes,
        [double]$osMemory.FreePhysicalMemory / 1024
    )
    $commitHeadroomMiB = ([double]$perfMemory.CommitLimit - [double]$perfMemory.CommittedBytes) / 1MB
    if ($availableMiB -lt 2048 -or $commitHeadroomMiB -lt 2048) {
        throw ("Insufficient host memory for isolated WSL build: {0:N0} MiB available, {1:N0} MiB commit headroom. Close or pause other workloads until both exceed 2048 MiB, then retry. No runner was registered." -f $availableMiB, $commitHeadroomMiB)
    }

    $workflow = Invoke-GhJson @("api", "repos/$Repository/actions/workflows/$WorkflowFile")
    if ($workflow.state -ne "active") {
        throw "The owner-only workflow is not active on the repository default branch."
    }

    $distroList = ((& wsl.exe --list --quiet 2>$null | Out-String) -replace "\0", "")
    if ($distroList -notmatch "(?m)^\s*$([Regex]::Escape($RunnerDistro))\s*$") {
        throw "The isolated $RunnerDistro distro is missing. Run scripts/ci/Install-25124JitDistro.ps1 first."
    }

    & wsl.exe -d $RunnerDistro -u runner -- bash -lc 'set -euo pipefail; ! id -nG | tr " " "\n" | grep -qx sudo; ! mountpoint -q /mnt/c; ! command -v powershell.exe >/dev/null 2>&1; test -x /usr/local/bin/start-25124-jit.sh; test -x /opt/actions-runner/run.sh; test -x /opt/cargo/bin/rustc; test ! -e /home/runner/.jitconfig; test ! -e /opt/actions-runner/.runner; test ! -e /opt/actions-runner/.credentials; ! pgrep -f "[R]unner.Listener" >/dev/null'
    if ($LASTEXITCODE -ne 0) {
        throw "The isolated WSL runner is not clean or failed its no-sudo/no-Windows-access checks."
    }

    $encodedTargetRef = [Uri]::EscapeDataString($TargetRef)
    $targetSha = (& gh api "repos/$Repository/git/ref/heads/$encodedTargetRef" --jq .object.sha 2>&1 | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $targetSha -notmatch "^[0-9a-f]{40}$") {
        throw "Could not resolve the approved target ref '$TargetRef'."
    }

    New-Item -ItemType Directory -Path $LogRoot -Force | Out-Null
    New-Item -ItemType Directory -Path $RequestRoot -Force | Out-Null

    $runnerRequestPath = Join-Path $RequestRoot "runner-request.json"
    $runnerRequest = @{
        name = $RunnerName
        runner_group_id = 1
        labels = @("self-hosted", "Linux", "X64", $RunnerLabel)
        work_folder = "_work"
    } | ConvertTo-Json -Depth 4 -Compress
    [IO.File]::WriteAllText($runnerRequestPath, $runnerRequest, (New-Object System.Text.UTF8Encoding($false)))

    Write-Output "Creating one-job JIT runner for $Repository."
    $jitResponse = Invoke-GhJson @("api", "--method", "POST", "--input", $runnerRequestPath, "repos/$Repository/actions/runners/generate-jitconfig")
    $runnerId = [int]$jitResponse.runner.id
    if ($runnerId -gt 0) { $cleanupRequired = $true }
    $jitConfig = [string]$jitResponse.encoded_jit_config
    if ($runnerId -le 0 -or [string]::IsNullOrWhiteSpace($jitConfig)) {
        throw "GitHub did not return a usable JIT runner configuration."
    }

    # The one-time config crosses into WSL only over stdin; it is never placed on a
    # Windows command line, written to a host file, echoed, or included in a log.
    Write-JitConfigToWsl -Config $jitConfig
    $jitConfig = $null

    Write-Output "Starting the isolated Linux runner process."
    $runnerProcess = Start-Process -FilePath (Join-Path $env:WINDIR "System32\wsl.exe") -ArgumentList "-d $RunnerDistro -u runner -- /usr/local/bin/start-25124-jit.sh" -PassThru -WindowStyle Hidden -RedirectStandardOutput $RunnerStdout -RedirectStandardError $RunnerStderr

    $isOnline = $false
    for ($attempt = 0; $attempt -lt 60; $attempt++) {
        if ($runnerProcess.HasExited) {
            throw "The JIT runner exited before becoming online. Inspect $RunnerStdout and $RunnerStderr."
        }
        $registered = Get-RepositoryRunners | Where-Object { $_.id -eq $runnerId } | Select-Object -First 1
        if ($registered -and $registered.status -eq "online") {
            $isOnline = $true
            break
        }
        Start-Sleep -Seconds 2
    }
    if (-not $isOnline) {
        throw "The JIT runner did not become online within 120 seconds."
    }

    $dispatchPath = Join-Path $RequestRoot "dispatch.json"
    $dispatchBody = @{
        ref = "main"
        inputs = @{
            request_id = $RequestId
            target_ref = $TargetRef
        }
    } | ConvertTo-Json -Depth 5 -Compress
    [IO.File]::WriteAllText($dispatchPath, $dispatchBody, (New-Object System.Text.UTF8Encoding($false)))

    Write-Output "Dispatching the owner-only workflow for $TargetRef at $targetSha."
    Invoke-GhNoOutput @("api", "--method", "POST", "--input", $dispatchPath, "repos/$Repository/actions/workflows/$WorkflowFile/dispatches")

    $run = $null
    for ($attempt = 0; $attempt -lt 45; $attempt++) {
        $runs = Invoke-GhJson @("api", "repos/$Repository/actions/workflows/$WorkflowFile/runs?event=workflow_dispatch&branch=main&per_page=30")
        $run = @($runs.workflow_runs) | Where-Object { $_.display_title -eq $DisplayTitle -and $_.actor.login -eq $ExpectedLogin } | Select-Object -First 1
        if ($run) {
            $runId = [int64]$run.id
            $runUrl = [string]$run.html_url
            break
        }
        Start-Sleep -Seconds 2
    }
    if (-not $runId) {
        throw "The dispatched workflow run could not be identified by its unique request ID."
    }

    $deadline = [DateTime]::UtcNow.AddMinutes($TimeoutMinutes)
    $queueDeadline = [DateTime]::UtcNow.AddMinutes($QueueTimeoutMinutes)
    do {
        $run = Invoke-GhJson @("api", "repos/$Repository/actions/runs/$runId")
        if ($run.status -eq "completed") {
            $runConclusion = [string]$run.conclusion
            break
        }
        if ($run.status -eq "queued" -and [DateTime]::UtcNow -gt $queueDeadline) {
            throw "The JIT workflow remained queued beyond its $QueueTimeoutMinutes-minute queue limit."
        }
        if ([DateTime]::UtcNow -gt $deadline) {
            throw "The JIT workflow exceeded the $TimeoutMinutes-minute execution limit."
        }
        Start-Sleep -Seconds 5
    } while ($true)

    if ($runConclusion -ne "success") {
        throw "The owner-dispatched validation workflow completed with conclusion '$runConclusion'."
    }

    if ($runnerProcess -and -not $runnerProcess.HasExited) {
        if (-not $runnerProcess.WaitForExit(30000)) {
            throw "The workflow completed but the one-job JIT runner process did not exit."
        }
    }

    # Verify GitHub removed the JIT runner automatically; explicitly delete any
    # residual offline registration instead of leaving a reusable credential.
    $remaining = Get-RepositoryRunners | Where-Object { $_.id -eq $runnerId }
    if ($remaining) {
        Invoke-GhNoOutput @("api", "--method", "DELETE", "repos/$Repository/actions/runners/$runnerId")
        $remaining = Get-RepositoryRunners | Where-Object { $_.id -eq $runnerId }
        if ($remaining) {
            throw "The JIT runner registration still exists after explicit removal."
        }
    }

    $completed = $true
    Write-Output "Workflow succeeded: $runUrl"
    Write-Output "Validated ref: $TargetRef ($targetSha)"
    Write-Output "JIT runner $RunnerName was removed from GitHub."
}
catch {
    $failure = $_
    if ($runId) {
        try { Invoke-GhNoOutput @("api", "--method", "POST", "repos/$Repository/actions/runs/$runId/cancel") } catch {}
    }
    throw $failure
}
finally {
    if ($cleanupRequired) {
        if ($runnerProcess -and -not $runnerProcess.HasExited) {
            try { Stop-Process -Id $runnerProcess.Id -Force -ErrorAction SilentlyContinue } catch {}
        }
        try {
            # No job process should survive the JIT listener. This also clears a
            # pending JIT config if dispatch failed before the job was assigned.
            Remove-LocalJobState
        }
        catch {
            Write-Warning "Local JIT cleanup requires attention: $($_.Exception.Message)"
        }
        if ($runnerId) {
            try {
                $remaining = Get-RepositoryRunners | Where-Object { $_.id -eq $runnerId }
                if ($remaining) {
                    Invoke-GhNoOutput @("api", "--method", "DELETE", "repos/$Repository/actions/runners/$runnerId")
                }
            }
            catch {
                Write-Warning "GitHub runner deregistration requires attention: $($_.Exception.Message)"
            }
        }
        try { & wsl.exe --terminate $RunnerDistro | Out-Null } catch {}
    }

    $jitConfig = $null
    Remove-Item -LiteralPath $RequestRoot -Recurse -Force -ErrorAction SilentlyContinue
    if ($completed) {
        Write-Output "Runner output logs: $RunnerStdout ; $RunnerStderr"
    }
}
