# Installs Code Arena for this user (no administrator): Windows x64 and arm64.
#
#   irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 | iex
#
# A failed install ends powershell -c "irm ... | iex" with 1, as it does powershell -File install.ps1.
#
# It takes the latest release (or $env:CODE_ARENA_VERSION, e.g. 1.6.0) from the project's GitHub releases, or from
# $env:CODE_ARENA_MIRROR: a folder an admin serves (http or https) holding a release's files as they are on the
# releases page, SHA256SUMS and the archives. The archive is checked against SHA256SUMS and refused when its line is
# missing or does not match. SHA256SUMS comes from the same place as the archive, so the check catches a broken or
# cut-short download, not a release replaced by someone who can also replace its SHA256SUMS. The programs are not
# signed.
#
# The archive's files (code-arena.exe, code-arena-ide.exe, README.txt, LICENSE) go together into
# $env:CODE_ARENA_INSTALL_DIR (default %LOCALAPPDATA%\Programs\code-arena); other files there are left as they are.
# A program there that is running is moved aside (code-arena.exe.old) and goes on running; the new one takes its
# place. That folder is added to this user's PATH unless $env:CODE_ARENA_NO_MODIFY_PATH is 1.
# $env:CODE_ARENA_PLATFORM (win-x64 or win-arm64) names the build when the system's own is not the one wanted.
#
# The script is one function, called on its last line: a download of it that is cut short runs nothing.

function Install-CodeArena {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $releases = 'https://github.com/Binchitects/code-arena/releases'

    function Fail([string]$why) { throw "Code Arena was not installed: $why" }

    function Fetch([string]$url, [string]$file) {
        if ($url -notmatch '^https?://') { Fail "$url is not an http or https address." }
        try {
            Invoke-WebRequest -Uri $url -OutFile $file -UseBasicParsing
        } catch {
            Fail "$url could not be downloaded ($($_.Exception.Message))."
        }
    }

    # The lines of SHA256SUMS as (sum, name) pairs; a leading * is sha256sum's binary mark.
    function Read-Sums([string]$file) {
        foreach ($line in [System.IO.File]::ReadAllLines($file)) {
            $parts = $line.Trim() -split '\s+', 2
            if ($parts.Count -eq 2) {
                [pscustomobject]@{ Sum = $parts[0].ToLowerInvariant(); Name = $parts[1].Trim().TrimStart('*') }
            }
        }
    }

    # PowerShell 5.1 may offer only old TLS; GitHub needs 1.2.
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch { }

    $onWindows = ($null -eq $IsWindows) -or $IsWindows
    if ($env:CODE_ARENA_PLATFORM) {
        $rid = $env:CODE_ARENA_PLATFORM
        if ($rid -notin @('win-x64', 'win-arm64')) { Fail "CODE_ARENA_PLATFORM ($rid) is not win-x64 or win-arm64." }
    } else {
        if (-not $onWindows) { Fail 'this script is for Windows; on Linux and macOS, use install.sh.' }
        # The system's processor, not this process's (an x64 PowerShell on an arm64 Windows says AMD64).
        $arch = $null
        try { $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString() } catch { }
        if (-not $arch) {
            $arch = $env:PROCESSOR_ARCHITEW6432
            if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
        }
        switch -regex ($arch) {
            '^(X64|AMD64)$' { $rid = 'win-x64' }
            '^(Arm64|ARM64)$' { $rid = 'win-arm64' }
            default { Fail "there is no Code Arena build for this processor ($arch); the builds are for x64 and arm64." }
        }
    }

    $dest = $env:CODE_ARENA_INSTALL_DIR
    if (-not $dest) {
        if (-not $env:LOCALAPPDATA) { Fail 'LOCALAPPDATA is not set: set CODE_ARENA_INSTALL_DIR to the folder to install into.' }
        $dest = Join-Path $env:LOCALAPPDATA 'Programs\code-arena'
    }
    # A relative folder is taken from the current location and kept as a full path: a relative one on PATH would be
    # looked for in whatever folder a terminal is in.
    $dest = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($dest)
    $version = "$env:CODE_ARENA_VERSION".Trim().TrimStart('v')
    if ($version -and $version -notmatch '^[0-9A-Za-z.+-]+$') { Fail "CODE_ARENA_VERSION ($version) is not a version." }
    if ($env:CODE_ARENA_MIRROR) {
        $from = "$env:CODE_ARENA_MIRROR".TrimEnd('/')
    } elseif ($version) {
        $from = "$releases/download/v$version"
    } else {
        $from = "$releases/latest/download"
    }

    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('code-arena-install.' + [guid]::NewGuid().ToString('N'))
    $stage = $null
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        $shown = if ($version) { $version } else { '(latest)' }
        Write-Host "Looking in $from for Code Arena $shown for $rid"
        $sumsFile = Join-Path $tmp 'SHA256SUMS'
        Fetch "$from/SHA256SUMS" $sumsFile
        $sums = @(Read-Sums $sumsFile)

        if ($version) {
            $name = "code-arena-$version-$rid.zip"
        } else {
            $pattern = '^code-arena-([0-9A-Za-z.+-]+)-' + [regex]::Escape($rid) + '\.zip$'
            $names = @($sums | Where-Object { $_.Name -match $pattern } | ForEach-Object { $_.Name } | Sort-Object -Unique)
            if ($names.Count -eq 0) { Fail "SHA256SUMS at $from lists no build for $rid." }
            if ($names.Count -gt 1) { Fail "SHA256SUMS at $from lists more than one version for ${rid}: set CODE_ARENA_VERSION to the one to install." }
            $name = $names[0]
            $version = ([regex]::Match($name, $pattern)).Groups[1].Value
        }

        $want = @($sums | Where-Object { $_.Name -eq $name } | ForEach-Object { $_.Sum } | Sort-Object -Unique)
        if ($want.Count -eq 0) { Fail "SHA256SUMS at $from has no line for $name, so it cannot be checked." }
        if ($want.Count -ne 1 -or $want[0] -notmatch '^[0-9a-f]{64}$') { Fail "SHA256SUMS at $from does not give one SHA-256 for $name." }

        Write-Host "Downloading $name"
        $archive = Join-Path $tmp $name
        Fetch "$from/$name" $archive
        $got = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash.ToLowerInvariant()
        if ($got -ne $want[0]) { Fail "$name does not match SHA256SUMS (its SHA-256 is $got, the list's $($want[0])): it was not installed." }
        Write-Host 'Checked against SHA256SUMS from the same place (not a signature: the programs are not signed).'

        $unpacked = Join-Path $tmp 'x'
        try {
            Expand-Archive -LiteralPath $archive -DestinationPath $unpacked
        } catch {
            Fail "$name could not be unpacked ($($_.Exception.Message))."
        }
        $src = Join-Path $unpacked "code-arena-$version-$rid"
        if (-not (Test-Path -LiteralPath (Join-Path $src 'code-arena.exe') -PathType Leaf)) {
            Fail "$name does not hold code-arena-$version-$rid\code-arena.exe."
        }

        New-Item -ItemType Directory -Force -Path $dest | Out-Null
        $was = Test-Path -LiteralPath (Join-Path $dest 'code-arena.exe')
        # What an earlier update moved aside, when it is no longer running.
        Get-ChildItem -LiteralPath $dest -Filter 'code-arena*.old*' -File -ErrorAction SilentlyContinue |
            ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }

        # Copied beside the install first (the same volume), then each moved into place: a running program is
        # moved aside first, and every file is put back as it was when one cannot be replaced.
        $stage = Join-Path $dest ('.code-arena-install.' + [guid]::NewGuid().ToString('N'))
        Copy-Item -LiteralPath $src -Destination $stage -Recurse
        $files = @(Get-ChildItem -LiteralPath $stage -File | Sort-Object { $_.Name -eq 'code-arena.exe' })
        $done = @()
        try {
            foreach ($f in $files) {
                $target = Join-Path $dest $f.Name
                $aside = $null
                if (Test-Path -LiteralPath $target) {
                    $aside = "$target.old"
                    if (Test-Path -LiteralPath $aside) {
                        Remove-Item -LiteralPath $aside -Force -ErrorAction SilentlyContinue
                        if (Test-Path -LiteralPath $aside) { $aside = "$target.old-" + [guid]::NewGuid().ToString('N').Substring(0, 8) }
                    }
                    Move-Item -LiteralPath $target -Destination $aside
                }
                $done += , @($target, $aside)
                Move-Item -LiteralPath $f.FullName -Destination $target
            }
        } catch {
            $why = $_.Exception.Message
            [array]::Reverse($done)
            foreach ($d in $done) {
                if (Test-Path -LiteralPath $d[0]) { Remove-Item -LiteralPath $d[0] -Force -ErrorAction SilentlyContinue }
                if ($d[1]) { Move-Item -LiteralPath $d[1] -Destination $d[0] -Force -ErrorAction SilentlyContinue }
            }
            Fail "the files in $dest could not be replaced ($why); they were put back as they were."
        }
        foreach ($d in $done) {
            if ($d[1]) { Remove-Item -LiteralPath $d[1] -Force -ErrorAction SilentlyContinue }
        }

        Write-Host ''
        if ($was) {
            Write-Host "Code Arena $version ($rid) replaced the one in $dest. A Code Arena that is running goes on as it was until it is started again."
        } else {
            Write-Host "Code Arena $version ($rid) is in $dest."
        }

        $run = 'code-arena'
        $onPath = @("$env:Path" -split ';' | Where-Object { $_.TrimEnd('\') -eq $dest.TrimEnd('\') }).Count -gt 0
        if (-not $onPath) {
            if ($onWindows -and "$env:CODE_ARENA_NO_MODIFY_PATH" -ne '1') {
                # The user's PATH as it is kept (its %VARIABLES% unexpanded), with this folder after it.
                $key = Get-Item -LiteralPath 'HKCU:\Environment'
                $userPath = $key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
                if (-not (@("$userPath" -split ';' | Where-Object { $_.TrimEnd('\') -eq $dest.TrimEnd('\') }).Count -gt 0)) {
                    $newPath = if ($userPath) { "$($userPath.TrimEnd(';'));$dest" } else { $dest }
                    Set-ItemProperty -LiteralPath 'HKCU:\Environment' -Name 'Path' -Value $newPath -Type ExpandString
                    # Setting a variable through .NET tells Windows the environment changed: new terminals see it.
                    [Environment]::SetEnvironmentVariable('CODE_ARENA_INSTALLING', '1', 'User')
                    [Environment]::SetEnvironmentVariable('CODE_ARENA_INSTALLING', $null, 'User')
                    Write-Host "$dest is added to your PATH: open a new terminal to run code-arena by name."
                }
                $env:Path = "$env:Path;$dest"
            } else {
                $run = "& '$(Join-Path $dest 'code-arena.exe')'"
                Write-Host "$dest is not on your PATH."
            }
        }
        Write-Host ''
        Write-Host 'Next, sign in to your Arena (your API key is under Your account, API key):'
        Write-Host "  $run login --url https://YOUR-ARENA"
        Write-Host "Then $run doctor checks it, and $run install adds shortcuts and Open in Code Arena on folders."
    } finally {
        if ($stage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# Run as a file, a failure is said and ends it with 1. Through iex it is an error, which ends powershell -c "irm ... |
# iex" with 1 while an open PowerShell stays open (exit would close it); $LASTEXITCODE is 1 then, 0 after an install.
try {
    Install-CodeArena
    $global:LASTEXITCODE = 0
} catch {
    if ($PSCommandPath) {
        Write-Host $_.Exception.Message -ForegroundColor Red
        exit 1
    }
    $global:LASTEXITCODE = 1
    throw
}
