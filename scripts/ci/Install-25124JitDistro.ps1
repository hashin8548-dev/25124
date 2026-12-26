[CmdletBinding()]
param(
    [string]$SourceDistro = "Debian",
    [string]$RunnerDistro = "25124-JIT"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RunnerVersion = "2.339.1"
$RunnerSha256 = "54f810059f43463d2caf9d57fec2fc04fab8f57fd207c6d77be57ff7f07ba11f"
$RunnerUrl = "https://github.com/actions/runner/releases/download/v$RunnerVersion/actions-runner-linux-x64-$RunnerVersion.tar.gz"
$InstallRoot = Join-Path $env:LOCALAPPDATA "25124-JIT"
$BootstrapRoot = Join-Path $env:TEMP "25124-JIT-provision"
$ExportPath = Join-Path $BootstrapRoot "debian-rootfs.tar"

function Get-WslDistroNames {
    $raw = (& wsl.exe --list --quiet 2>$null | Out-String) -replace "`0", ""
    return @($raw -split "`r?`n" | ForEach-Object { $_.Trim() } | Where-Object { $_ })
}

function Invoke-WslRootScript {
    param([Parameter(Mandatory)][string]$Script)
    $encoded = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($Script))
    & wsl.exe -d $RunnerDistro -u root -- bash -lc "printf '%s' '$encoded' | base64 -d | bash"
    if ($LASTEXITCODE -ne 0) {
        throw "WSL provisioning command failed with exit code $LASTEXITCODE."
    }
}

if (-not (Get-Command wsl.exe -ErrorAction SilentlyContinue)) {
    throw "WSL is not installed or wsl.exe is unavailable."
}

$installed = Get-WslDistroNames
if ($installed -contains $RunnerDistro) {
    Write-Output "The dedicated $RunnerDistro distribution already exists; it was not overwritten."
    & wsl.exe -d $RunnerDistro -u runner -- bash -lc 'id; test -x /usr/local/bin/start-25124-jit.sh; test -x /opt/actions-runner/run.sh; test -x /opt/cargo/bin/rustc'
    if ($LASTEXITCODE -ne 0) {
        throw "The existing $RunnerDistro distribution failed its runner readiness check."
    }
    exit 0
}
if (-not ($installed -contains $SourceDistro)) {
    throw "Source WSL distribution '$SourceDistro' is not installed."
}
if (Test-Path -LiteralPath $InstallRoot) {
    throw "Install path already exists but the WSL distribution is not registered. Refusing to overwrite $InstallRoot."
}

New-Item -ItemType Directory -Path $BootstrapRoot -Force | Out-Null
try {
    Write-Output "Exporting $SourceDistro to create an independent runner environment."
    & wsl.exe --export $SourceDistro $ExportPath
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $ExportPath)) {
        throw "WSL export failed."
    }

    New-Item -ItemType Directory -Path (Split-Path -Parent $InstallRoot) -Force | Out-Null
    Write-Output "Importing the isolated $RunnerDistro distribution."
    & wsl.exe --import $RunnerDistro $InstallRoot $ExportPath --version 2
    if ($LASTEXITCODE -ne 0) {
        throw "WSL import failed."
    }
}
finally {
    Remove-Item -LiteralPath $ExportPath -Force -ErrorAction SilentlyContinue
}

$bootstrap = @'
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive

# Remove every cloned human account and its home; the original Debian distro is untouched.
while IFS=: read -r account _ uid _ _ home _; do
  if [[ "$uid" =~ ^[0-9]+$ ]] && (( uid >= 1000 && uid < 60000 )) && [[ "$account" != "nobody" ]]; then
    userdel --remove "$account" 2>/dev/null || true
  fi
done < /etc/passwd
find /home -mindepth 1 -maxdepth 1 -exec rm -rf -- {} + 2>/dev/null || true
groupdel ACER 2>/dev/null || true

apt-get update
apt-get install -y --no-install-recommends   ca-certificates curl git git-lfs jq file unzip python3   build-essential pkg-config cmake clang libclang-dev   libasound2-dev libudev-dev libwayland-dev libxkbcommon-dev   libxkbcommon-x11-dev libx11-dev libxrandr-dev libxi-dev   libxcursor-dev libegl1-mesa-dev libgl1-mesa-dev   libvulkan1 mesa-vulkan-drivers vulkan-tools libssl-dev libzstd-dev

git lfs install --system

# Install the official GitHub Actions runner from a pinned release and verify its published digest.
install -d -m 0755 /opt/actions-runner
curl --fail --location --retry 3 --proto '=https' --tlsv1.2   "https://github.com/actions/runner/releases/download/v2.339.1/actions-runner-linux-x64-2.339.1.tar.gz"   --output /tmp/actions-runner-linux-x64.tar.gz
echo "54f810059f43463d2caf9d57fec2fc04fab8f57fd207c6d77be57ff7f07ba11f  /tmp/actions-runner-linux-x64.tar.gz" | sha256sum --check -
tar -xzf /tmp/actions-runner-linux-x64.tar.gz -C /opt/actions-runner
rm -f /tmp/actions-runner-linux-x64.tar.gz
/opt/actions-runner/bin/installdependencies.sh

# Install a root-owned, read-only stable Rust toolchain. Cargo's mutable cache is per-job.
install -d -m 0755 /opt/rustup /opt/cargo
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |   env CARGO_HOME=/opt/cargo RUSTUP_HOME=/opt/rustup sh -s --     -y --default-toolchain stable --profile minimal --component rustfmt --component clippy
chown -R root:root /opt/rustup /opt/cargo /opt/actions-runner
chmod -R a+rX /opt/rustup /opt/cargo /opt/actions-runner

# A standard account with no sudo group membership executes every workflow step.
useradd --create-home --uid 1000 --user-group --shell /bin/bash runner
passwd -l runner >/dev/null 2>&1 || true
install -d -o runner -g runner -m 0700 /home/runner

# The runner can create its one-job credentials and work/log directories but cannot
# replace root-owned runner binaries or delete root-owned top-level files (sticky bit).
chown root:runner /opt/actions-runner
chmod 1770 /opt/actions-runner
install -d -o runner -g runner -m 0700   /opt/actions-runner/_work /opt/actions-runner/_diag /opt/actions-runner/_temp

cat > /usr/local/bin/start-25124-jit.sh <<'RUNNER_SCRIPT'
#!/usr/bin/env bash
set -euo pipefail
umask 077
config_file="/home/runner/.jitconfig"
if [[ ! -s "$config_file" ]]; then
  echo "No one-time JIT configuration is present." >&2
  exit 2
fi
jit_config="$(cat "$config_file")"
rm -f "$config_file"
export HOME=/home/runner
export RUSTUP_HOME=/opt/rustup
export CARGO_HOME=/opt/cargo
export PATH="/opt/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
cd /opt/actions-runner
exec ./run.sh --jitconfig "$jit_config"
RUNNER_SCRIPT
chown root:root /usr/local/bin/start-25124-jit.sh
chmod 0755 /usr/local/bin/start-25124-jit.sh

# This distro has no Windows drive mounts or Windows executable interop.
cat > /etc/wsl.conf <<'WSL_CONFIG'
[boot]
systemd=true

[automount]
enabled=false

[interop]
enabled=false
appendWindowsPath=false

[user]
default=runner
WSL_CONFIG

rm -rf /tmp/* /var/tmp/*
sync
'@

Write-Output "Provisioning packages, immutable runner binaries, Rust, and the unprivileged account."
Invoke-WslRootScript -Script $bootstrap
& wsl.exe --terminate $RunnerDistro
if ($LASTEXITCODE -ne 0) {
    throw "Could not restart the isolated WSL distribution after applying its security configuration."
}

Write-Output "Verifying the isolated execution boundary."
$groups = (& wsl.exe -d $RunnerDistro -u runner -- id -nG 2>&1 | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $groups -match '(^|\s)sudo(\s|$)') {
    throw "The runner account has sudo privileges or its identity check failed: $groups"
}
& wsl.exe -d $RunnerDistro -u runner -- mountpoint -q /mnt/c
if ($LASTEXITCODE -eq 0) {
    throw "The Windows C: drive is mounted inside the runner distro."
}
& wsl.exe -d $RunnerDistro -u runner -- powershell.exe -NoProfile -Command "exit 0"
if ($LASTEXITCODE -eq 0) {
    throw "Windows executable interop is available inside the runner distro."
}
foreach ($pathToReject in @("/home/ACER", "/home/runner/.jitconfig", "/opt/actions-runner/.runner", "/opt/actions-runner/.credentials")) {
    & wsl.exe -d $RunnerDistro -u runner -- test ! -e $pathToReject
    if ($LASTEXITCODE -ne 0) {
        throw "Unexpected private or persistent state exists in the runner distro: $pathToReject"
    }
}
foreach ($pathToRequire in @("/usr/local/bin/start-25124-jit.sh", "/opt/actions-runner/run.sh", "/opt/actions-runner/bin/Runner.Listener", "/opt/cargo/bin/rustc", "/opt/cargo/bin/cargo")) {
    & wsl.exe -d $RunnerDistro -u runner -- test -x $pathToRequire
    if ($LASTEXITCODE -ne 0) {
        throw "A required runner/toolchain executable is missing: $pathToRequire"
    }
}
& wsl.exe -d $RunnerDistro -u runner -- env RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo /opt/cargo/bin/rustc --version
if ($LASTEXITCODE -ne 0) {
    throw "The pinned Rust toolchain did not run from the shared toolchain home."
}
& wsl.exe -d $RunnerDistro -u runner -- env RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo /opt/cargo/bin/cargo --version
if ($LASTEXITCODE -ne 0) {
    throw "Cargo did not run from the shared toolchain home."
}
Write-Output "PASS: runner is non-sudo, has no Windows mount/interop, has no cloned user/credentials, and the verified runner/Rust toolchain is executable."
Write-Output "Ready: $RunnerDistro is isolated, rootless for jobs, and contains a verified one-job JIT runner."
