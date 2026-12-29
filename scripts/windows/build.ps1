# Builds, installs, updates and removes the programs. Run without arguments for
# the commands. Never needs an administrator, and never has the daemon started
# at login: only `local-dict-ai service install` does that.
#
# LOCAL_DICT_AI_HOME moves the data, and with them the daemon that is stopped
# and started: together with -Destination it makes a separate installation.
param(
    [string]$Command,
    [string]$Destination = "$env:LOCALAPPDATA\Programs\local-dict-ai"
)
$ErrorActionPreference = 'Stop'

$Programs = 'local-dict-ai.exe', 'local-dict-ai-daemon.exe'
# In the zip, and so next to the programs that were installed from a release.
$Licenses = 'LICENSE', 'THIRD-PARTY-LICENSES.txt'
$Features = 'local-dict-ai-daemon/vulkan,local-dict-ai-daemon/microphone'
$Repo = Split-Path (Split-Path $PSScriptRoot)
# Relative to the repository, where cargo runs.
$Target = [IO.Path]::Combine($Repo, 'target')
if ($env:CARGO_TARGET_DIR) { $Target = [IO.Path]::Combine($Repo, $env:CARGO_TARGET_DIR) }
$Release = "$Target\release"
$Destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination).TrimEnd('\')

function Fail($message) {
    [Console]::Error.WriteLine("error: $message")
    exit 1
}

# Leaves the exit code in $LASTEXITCODE.
function Invoke-Client($directory, [string[]]$arguments) {
    & "$directory\local-dict-ai.exe" $arguments
}

function Find-Prerequisites {
    foreach ($program in 'cargo', 'git') {
        if (-not (Get-Command $program -ErrorAction SilentlyContinue)) { Fail "$program is not in the PATH" }
    }
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $studio = $null
    if (Test-Path -LiteralPath $vswhere) {
        $studio = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    }
    if (-not $studio) { Fail 'the C++ tools of Visual Studio are missing: see docs/windows.md' }
    if (-not (Get-Command cmake -ErrorAction SilentlyContinue)) {
        $cmake = "$studio\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin"
        if (-not (Test-Path -LiteralPath "$cmake\cmake.exe")) { Fail 'CMake is neither in the PATH nor in Visual Studio' }
        $env:PATH += ";$cmake"
    }
    # Where docs/windows.md installs it.
    if (-not $env:VULKAN_SDK) { $env:VULKAN_SDK = 'C:\VulkanSDK\1.4.350.0' }
    if (-not (Test-Path -LiteralPath "$env:VULKAN_SDK\Bin\glslc.exe")) {
        Fail "there is no Vulkan SDK in ${env:VULKAN_SDK}: see docs/windows.md, or set VULKAN_SDK"
    }
}

function Build {
    Find-Prerequisites
    # Windows does not let cargo replace a program that is running.
    if (Get-Process local-dict-ai-daemon -ErrorAction SilentlyContinue | Where-Object Path -eq "$Release\local-dict-ai-daemon.exe") {
        Fail "the daemon is running from the build directory: & '$Release\local-dict-ai.exe' service stop"
    }
    Push-Location -LiteralPath $Repo
    try {
        & cargo build --release --locked --features $Features
        if ($LASTEXITCODE) { Fail 'the build failed' }
        $commit = & git describe --always --dirty --abbrev=12 '--exclude=*'
        if ($LASTEXITCODE) { Fail 'git does not tell the commit' }
    } finally {
        Pop-Location
    }
    $version = Invoke-Client $Release '--version'
    if ($LASTEXITCODE) { Fail "$Release\local-dict-ai.exe does not work" }

    $output = "$Target\windows"
    New-Item -ItemType Directory -Force $output | Out-Null
    Set-Content -LiteralPath "$output\version.txt" -Encoding Ascii $version, "commit $commit"
    $zip = "$output\$($version -replace ' ', '-')-$commit.zip"
    $files = @($Programs | ForEach-Object { "$Release\$_" }) + @($Licenses | ForEach-Object { "$Repo\$_" }) + "$output\version.txt"
    Compress-Archive -Force -LiteralPath $files -DestinationPath $zip
    Write-Output "built $zip"
}

# Also stops the daemon, if it is running.
function Start-Installed {
    Invoke-Client $Destination 'service', 'restart'
    if ($LASTEXITCODE) { return $false }
    Invoke-Client $Destination 'status' | Out-Null
    return $LASTEXITCODE -eq 0
}

# Tells how to get a model, if there is none to dictate with. The programs are
# installed anyway: whatever goes wrong here is left to `local-dict-ai doctor`.
function Show-ModelSuggestion {
    try {
        $report = (Invoke-Client $Destination 'doctor', '--format', 'json') -join "`n" | ConvertFrom-Json
        $report.checks | Where-Object { $_.check -eq 'model' -and $_.status -eq 'problem' } |
            ForEach-Object { Write-Output "$($_.message): $($_.remedy)" }
    } catch { }
}

# NAME.old is the copy that was replaced. It stays until a new one answers: if
# several in a row do not, it is still the one before them.
function Install {
    Build
    New-Item -ItemType Directory -Force $Destination | Out-Null
    foreach ($name in $Programs) {
        Copy-Item -Force -LiteralPath "$Release\$name" "$Destination\$name.new"
    }
    # The new client: if it cannot run, nothing has changed yet.
    Invoke-Client $Release 'service', 'stop'
    if ($LASTEXITCODE) { Fail 'the daemon does not stop: nothing was replaced' }
    foreach ($name in $Programs) {
        $program = "$Destination\$name"
        if ((Test-Path -LiteralPath $program) -and -not (Test-Path -LiteralPath "$program.old")) {
            Move-Item -LiteralPath $program "$program.old"
        }
        Move-Item -Force -LiteralPath "$program.new" $program
    }
    if (-not (Start-Installed)) {
        $back = 'there was no previous copy here'
        if (Test-Path -LiteralPath "$Destination\local-dict-ai-daemon.exe.old") { $back = 'to go back to the previous one: build.ps1 rollback' }
        Fail "the new copy in $Destination does not answer; $back"
    }
    Remove-Files '.old'
    Write-Output "installed; client: $Destination\local-dict-ai.exe"
    Show-ModelSuggestion
}

function Restore {
    foreach ($name in $Programs) {
        $program = "$Destination\$name"
        if (-not (Test-Path -LiteralPath "$program.old")) { continue }
        # A program that is running can be renamed, not deleted.
        if (Test-Path -LiteralPath $program) { Move-Item -Force -LiteralPath $program "$program.new" }
        Move-Item -LiteralPath "$program.old" $program
    }
    if (-not (Start-Installed)) { Fail "the previous copy in $Destination does not answer either" }
    Remove-Files '.new'
    Write-Output 'back to the previous copy'
}

function Remove-Files([string[]]$suffixes) {
    foreach ($suffix in $suffixes) {
        foreach ($name in $Programs) {
            $file = "$Destination\$name$suffix"
            if (Test-Path -LiteralPath $file) { Remove-Item -Force -LiteralPath $file }
        }
    }
}

function Uninstall {
    # The value belongs to the last copy that was registered, maybe not this one.
    $run = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    $action = 'stop'
    if ($run.'local-dict-ai' -eq "`"$Destination\local-dict-ai-daemon.exe`"") { $action = 'uninstall' }
    Invoke-Client $Destination 'service', $action
    if ($LASTEXITCODE) { Fail 'the daemon does not stop: the programs were not removed' }
    Remove-Files '', '.old', '.new'
    foreach ($name in $Licenses) {
        if (Test-Path -LiteralPath "$Destination\$name") { Remove-Item -Force -LiteralPath "$Destination\$name" }
    }
    # Left by `local-dict-ai update`.
    Get-ChildItem -LiteralPath $Destination -Filter 'local-dict-ai*.exe.*.replaced' | Remove-Item -Force
    if (-not (Get-ChildItem -Force -LiteralPath $Destination)) { Remove-Item -LiteralPath $Destination }
    Write-Output 'removed the programs; configuration, models and logs are still there'
}

function Assert-Installed($name) {
    if (-not (Test-Path -LiteralPath "$Destination\$name")) { Fail "there is no $name in $Destination" }
}

switch ($Command) {
    'build' { Build }
    'install' { Install }
    'update' { Assert-Installed 'local-dict-ai.exe'; Install }
    'rollback' { Assert-Installed 'local-dict-ai-daemon.exe.old'; Restore }
    'uninstall' { Assert-Installed 'local-dict-ai.exe'; Uninstall }
    default {
        [Console]::Error.WriteLine(@"
usage: build.ps1 <command> [-Destination <directory>]
  build        compile, and pack the programs into a zip
  install      build, copy the programs to the destination and start the daemon
  update       the same, over the copy that is there
  rollback     after an install or update that failed, go back to the copy before
  uninstall    stop the daemon, do not start it at login, remove the programs
The destination is $Destination
"@)
        exit 2
    }
}
