# Installs Code Arena for this user (no administrator): Windows x64 and arm64.
#
#   irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 | iex
#
# A failed install ends powershell -c "irm ... | iex" with 1, as it does powershell -File install.ps1.
#
# It takes the latest release (or $env:CODE_ARENA_VERSION, e.g. 1.6.0) from the project's GitHub releases, or from
# $env:CODE_ARENA_MIRROR: a folder an admin serves (http or https) holding a release's files as they are on the
# releases page, SHA256SUMS, SHA256SUMS.sig and the archives (your Arena's mirror of the releases, when its admins
# keep one: they give its address). The archive is checked against SHA256SUMS and refused when its line is missing
# or does not match.
#
# A released install.ps1 carries Code Arena's release key (put below by the release), and checks that SHA256SUMS is
# signed with it (ECDSA P-256, with Windows' own cryptography): refused when the signature does not match, and
# refused too when no SHA256SUMS.sig can be had, for whatever reason. Releases made before releases were signed have
# no signature: $env:CODE_ARENA_ALLOW_UNSIGNED = '1' installs one from GitHub checked against its SHA256SUMS only
# (which catches a broken download, not a replaced release), never one from $env:CODE_ARENA_MIRROR, and never one
# whose signature does not match. A copy that carries no key checks no signature, and says so. The key protects only
# as far as the install.ps1 holding it does: take install.ps1 from GitHub, or from a copy you trust, not from the
# place that serves the release.
#
# Without $env:CODE_ARENA_VERSION, a release older than the Code Arena already in the install folder (its
# code-arena.exe --version) is refused: $env:CODE_ARENA_VERSION names it to install it anyway.
#
# The archive's files (code-arena.exe, code-arena-ide.exe, README.txt, LICENSE) go together into
# $env:CODE_ARENA_INSTALL_DIR (default %LOCALAPPDATA%\Programs\code-arena); other files there are left as they are.
# A program there that is running is moved aside (code-arena.exe.old) and goes on running; the new one takes its
# place. That folder is added to this user's PATH unless $env:CODE_ARENA_NO_MODIFY_PATH is 1. Then the program's own
# install adds the Start menu and desktop shortcuts and "Open in Code Arena" on folders and files in Explorer,
# unless $env:CODE_ARENA_NO_DESKTOP is 1.
# $env:CODE_ARENA_PLATFORM (win-x64 or win-arm64) names the build when the system's own is not the one wanted.
#
# The script is one function, called on its last line: a download of it that is cut short runs nothing.

function Install-CodeArena {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $releases = 'https://github.com/Binchitects/code-arena/releases'

    function Fail([string]$why) { throw "Code Arena was not installed: $why" }

    # Code Arena's release keys (PUBLIC KEY blocks), put here by the release (scripts/release-keys.sh stamp); none
    # here: no signature is checked.
    $releaseKeys = @'
'@

    # A DER ECDSA signature (SEQUENCE of the INTEGERs r and s, as openssl writes it) as Windows takes it: r and s,
    # 32 bytes each. $null when it is not one.
    function ConvertTo-P1363([byte[]]$der) {
        if ($der.Length -lt 8 -or $der.Length -gt 72 -or $der[0] -ne 0x30 -or $der[1] -ne ($der.Length - 2)) { return $null }
        $out = New-Object byte[] 64
        $at = 2
        foreach ($half in 0, 1) {
            if ($at + 2 -gt $der.Length -or $der[$at] -ne 0x02) { return $null }
            $len = [int]$der[$at + 1]
            $at += 2
            if ($len -lt 1 -or $len -gt 33 -or $at + $len -gt $der.Length) { return $null }
            $int = [byte[]]($der[$at..($at + $len - 1)])
            $at += $len
            $skip = 0
            while ($skip -lt $int.Length - 1 -and $int[$skip] -eq 0) { $skip++ }
            $n = $int.Length - $skip
            if ($n -gt 32) { return $null }
            [Array]::Copy($int, $skip, $out, $half * 32 + (32 - $n), $n)
        }
        if ($at -ne $der.Length) { return $null }
        return , $out
    }

    # Whether $sig (r and s) is the signature of the P-256 key $point (X and Y) over $data's SHA-256: with CNG on
    # Windows (PowerShell 5.1 too), with the key's parameters elsewhere (PowerShell 7).
    function Test-Signed([byte[]]$data, [byte[]]$sig, [byte[]]$point) {
        $sha = [System.Security.Cryptography.SHA256]::Create()
        $hash = $sha.ComputeHash($data)
        $ec = $null
        try {
            # BCRYPT_ECCKEY_BLOB: "ECS1" (an ECDSA P-256 public key), the size of a coordinate, then X and Y.
            $blob = New-Object byte[] 72
            [Array]::Copy([byte[]](0x45, 0x43, 0x53, 0x31, 0x20, 0, 0, 0), 0, $blob, 0, 8)
            [Array]::Copy($point, 0, $blob, 8, 64)
            $key = [System.Security.Cryptography.CngKey]::Import($blob, [System.Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
            $ec = New-Object System.Security.Cryptography.ECDsaCng($key)
        } catch {
            $q = New-Object System.Security.Cryptography.ECPoint
            $q.X = [byte[]]($point[0..31])
            $q.Y = [byte[]]($point[32..63])
            $p = New-Object System.Security.Cryptography.ECParameters
            $p.Curve = [System.Security.Cryptography.ECCurve+NamedCurves]::nistP256
            $p.Q = $q
            $ec = [System.Security.Cryptography.ECDsa]::Create($p)
        }
        try { return [bool]$ec.VerifyHash($hash, $sig) } catch { return $false }
    }

    # A version's numbers (four, the missing ones 0) and its pre-release (after a -), as Code Arena reads them; $null
    # when it is not a version.
    function Split-Version([string]$v) {
        $v = $v.Trim().TrimStart('v')
        $pre = ''
        $dash = $v.IndexOf('-')
        if ($dash -ge 0) {
            $pre = $v.Substring($dash + 1)
            $v = $v.Substring(0, $dash)
        }
        $numbers = New-Object 'decimal[]' 4
        $parts = $v.Split('.')
        for ($i = 0; $i -lt $parts.Length; $i++) {
            if ($parts[$i] -notmatch '^[0-9]+$') { return $null }
            if ($i -lt 4) { $numbers[$i] = [decimal]$parts[$i] }
        }
        return @{ Numbers = $numbers; Pre = $pre }
    }

    # Whether version $a is newer than $b (a pre-release comes before its release); not when either is not a version.
    function Test-Newer([string]$a, [string]$b) {
        $x = Split-Version $a
        $y = Split-Version $b
        if (-not $x -or -not $y) { return $false }
        for ($i = 0; $i -lt 4; $i++) {
            if ($x.Numbers[$i] -gt $y.Numbers[$i]) { return $true }
            if ($x.Numbers[$i] -lt $y.Numbers[$i]) { return $false }
        }
        if (-not $x.Pre -and $y.Pre) { return $true }
        if ($x.Pre -and $y.Pre) { return [string]::CompareOrdinal($x.Pre, $y.Pre) -gt 0 }
        return $false
    }

    # The version of the code-arena.exe at $exe (the last word of the first line its --version prints, within 10
    # seconds), or $null when there is none or it does not run here.
    function Get-InstalledVersion([string]$exe) {
        if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { return $null }
        $p = $null
        try {
            $start = New-Object System.Diagnostics.ProcessStartInfo
            $start.FileName = $exe
            $start.Arguments = '--version'
            $start.UseShellExecute = $false
            $start.RedirectStandardOutput = $true
            $start.CreateNoWindow = $true
            $p = [System.Diagnostics.Process]::Start($start)
            $read = $p.StandardOutput.ReadToEndAsync()
            if (-not $p.WaitForExit(10000)) {
                try { $p.Kill() } catch { }
                return $null
            }
            $first = @("$($read.Result)" -split "`r?`n")[0].Trim()
            $word = @($first -split '\s+')[-1]
            if ($word -match '^[0-9][0-9A-Za-z.+-]*$') { return $word }
        } catch {
        } finally {
            if ($p) { $p.Dispose() }
        }
        return $null
    }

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

        # SHA256SUMS checked against its signature before anything in it is read.
        $signed = $false
        $points = New-Object System.Collections.ArrayList
        $spki = [byte[]](0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04)
        foreach ($m in [regex]::Matches($releaseKeys, '-----BEGIN PUBLIC KEY-----([A-Za-z0-9+/=\s]+)-----END PUBLIC KEY-----')) {
            $der = [Convert]::FromBase64String(($m.Groups[1].Value -replace '\s', ''))
            $ok = $der.Length -eq 91
            for ($i = 0; $ok -and $i -lt $spki.Length; $i++) { if ($der[$i] -ne $spki[$i]) { $ok = $false } }
            if (-not $ok) { Fail 'this install.ps1 carries a release key that is not an ECDSA P-256 public key.' }
            [void]$points.Add([byte[]]($der[27..90]))
        }
        if ($points.Count -eq 0) {
            Write-Host 'This install.ps1 carries no release key: no signature is checked.'
        } else {
            $sigFile = Join-Path $tmp 'SHA256SUMS.sig'
            $gotSig = $true
            try { Invoke-WebRequest -Uri "$from/SHA256SUMS.sig" -OutFile $sigFile -UseBasicParsing } catch { $gotSig = $false }
            if (-not $gotSig) {
                $why = "$from has no SHA256SUMS.sig, or it could not be downloaded"
                if ($env:CODE_ARENA_MIRROR) { Fail "$why, and a mirror's release must be signed with Code Arena's release key." }
                if ("$env:CODE_ARENA_ALLOW_UNSIGNED" -notin @('1', 'yes', 'true')) {
                    Fail "$why, and this install.ps1 takes only releases signed with Code Arena's release key. Releases made before releases were signed have no signature: to install one checked against its SHA256SUMS only, run this again after `$env:CODE_ARENA_ALLOW_UNSIGNED = '1'."
                }
                Write-Host "${why}: the release's signature is not checked (CODE_ARENA_ALLOW_UNSIGNED is set)."
            } else {
                $sig = ConvertTo-P1363 ([System.IO.File]::ReadAllBytes($sigFile))
                $data = [System.IO.File]::ReadAllBytes($sumsFile)
                foreach ($point in $points) {
                    if ($sig -and (Test-Signed $data $sig $point)) { $signed = $true; break }
                }
                if (-not $signed) { Fail "SHA256SUMS at $from is not signed with Code Arena's release key: nothing was installed." }
            }
        }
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
            # A list served from anywhere signed with the key may be an older release's: not taken over a newer
            # install unless it is named.
            $have = Get-InstalledVersion (Join-Path $dest 'code-arena.exe')
            if ($have -and (Test-Newer $have $version)) {
                Fail "the release at $from is Code Arena $version, older than the $have in $dest. To install $version anyway, run this again after `$env:CODE_ARENA_VERSION = '$version'."
            }
        }

        $want = @($sums | Where-Object { $_.Name -eq $name } | ForEach-Object { $_.Sum } | Sort-Object -Unique)
        if ($want.Count -eq 0) { Fail "SHA256SUMS at $from has no line for $name, so it cannot be checked." }
        if ($want.Count -ne 1 -or $want[0] -notmatch '^[0-9a-f]{64}$') { Fail "SHA256SUMS at $from does not give one SHA-256 for $name." }

        Write-Host "Downloading $name"
        $archive = Join-Path $tmp $name
        Fetch "$from/$name" $archive
        $got = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash.ToLowerInvariant()
        if ($got -ne $want[0]) { Fail "$name does not match SHA256SUMS (its SHA-256 is $got, the list's $($want[0])): it was not installed." }
        if ($signed) {
            Write-Host "Checked: SHA256SUMS is signed with Code Arena's release key, and $name matches it."
        } else {
            Write-Host 'Checked against SHA256SUMS from the same place (not a signature: it catches a broken download only).'
        }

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
        # The Start menu's and the desktop's shortcuts and Explorer's "Open in Code Arena", by the program's own install.
        $desktop = $false
        if ($onWindows -and "$env:CODE_ARENA_NO_DESKTOP" -ne '1' -and (Test-Path -LiteralPath (Join-Path $dest 'code-arena-ide.exe'))) {
            try {
                & (Join-Path $dest 'code-arena.exe') install
                $desktop = $LASTEXITCODE -eq 0
            } catch { }
            if (-not $desktop) { Write-Host "The shortcuts and Explorer entries could not be added: run $run install." }
        }
        Write-Host ''
        Write-Host 'Next, sign in to your Arena (your API key is under Your account, API key):'
        Write-Host "  $run login --url https://YOUR-ARENA"
        Write-Host "Then $run doctor checks it. $run uninstall takes the shortcuts and Explorer entries away."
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
