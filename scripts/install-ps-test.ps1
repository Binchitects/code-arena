# Tests install.ps1's check of the release key's signature under the PowerShell that runs it (Windows PowerShell 5.1
# in CI, whose .NET Framework has CNG but no PEM import): a release signed with the key installs, one with no
# signature or another key's is refused, from a mirror and from GitHub (its address turned to 127.0.0.1); and a
# release older than the code-arena.exe installed (a stand-in compiled here) is refused unless it is named. The keys are made here for this run only (openssl, Git for Windows' when
# none is on PATH) and taken away with everything else; the release is served from 127.0.0.1 (python).
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-ps-test.ps1

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$work = Join-Path ([System.IO.Path]::GetTempPath()) ('code-arena-ps-test.' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$server = $null
$failed = 0

function Check([string]$what, [bool]$ok) {
    if ($ok) { Write-Host "ok    $what" } else { Write-Host "FAIL  $what"; $script:failed++ }
}

try {
    if (-not (Get-Command openssl -ErrorAction SilentlyContinue)) {
        $git = 'C:\Program Files\Git\usr\bin'
        if (Test-Path -LiteralPath (Join-Path $git 'openssl.exe')) { $env:Path = "$env:Path;$git" } else { throw 'openssl is not here' }
    }
    $python = (Get-Command python -ErrorAction SilentlyContinue)
    if (-not $python) { $python = Get-Command python3 }

    function Invoke-OpenSsl([string[]]$arguments) {
        $ErrorActionPreference = 'Continue'
        & openssl @arguments 2>$null | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "openssl $($arguments -join ' ') failed" }
    }

    # Throwaway keys: the project's and another.
    $keys = Join-Path $work 'keys'
    New-Item -ItemType Directory -Path $keys | Out-Null
    foreach ($k in 'key', 'other') {
        Invoke-OpenSsl @('ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', (Join-Path $keys "$k.pem"))
        Invoke-OpenSsl @('pkey', '-in', (Join-Path $keys "$k.pem"), '-pubout', '-out', (Join-Path $keys "$k.pub.pem"))
    }

    # Release 1.6.0 for win-x64, in signed/ (with the key), badsig/ (with the other) and nosig/.
    $www = Join-Path $work 'www'
    $src = Join-Path $work 'src\code-arena-1.6.0-win-x64'
    New-Item -ItemType Directory -Path $src | Out-Null
    foreach ($f in 'code-arena.exe', 'code-arena-ide.exe', 'README.txt', 'LICENSE') {
        [System.IO.File]::WriteAllText((Join-Path $src $f), "1.6.0`n")
    }
    $zip = Join-Path $work 'code-arena-1.6.0-win-x64.zip'
    Compress-Archive -Path $src -DestinationPath $zip
    $sum = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
    foreach ($d in 'signed', 'badsig', 'nosig', 'gh\latest\download', 'gh-u\latest\download') {
        $dir = Join-Path $www $d
        New-Item -ItemType Directory -Path $dir | Out-Null
        Copy-Item -LiteralPath $zip -Destination $dir
        [System.IO.File]::WriteAllText((Join-Path $dir 'SHA256SUMS'), "$sum  code-arena-1.6.0-win-x64.zip`n")
    }
    foreach ($pair in @(@('signed', 'key'), @('badsig', 'other'), @('gh\latest\download', 'key'))) {
        $dir = Join-Path $www $pair[0]
        Invoke-OpenSsl @('dgst', '-sha256', '-sign', (Join-Path $keys "$($pair[1]).pem"), '-out', (Join-Path $dir 'SHA256SUMS.sig'), (Join-Path $dir 'SHA256SUMS'))
    }

    # install.ps1 with the key put in, as scripts/release-keys.sh stamp puts it.
    $pem = [System.IO.File]::ReadAllText((Join-Path $keys 'key.pub.pem')).Replace("`r`n", "`n").TrimEnd("`n")
    $text = [System.IO.File]::ReadAllText((Join-Path $here 'install.ps1'))
    $mark = [regex]::Match($text, "(?m)^ *\`$releaseKeys = @'\r?\n'@")
    Check 'install.ps1 has one place for the release keys' ($mark.Success)
    $nl = if ($text.Contains("`r`n")) { "`r`n" } else { "`n" }
    $opening = $mark.Value.Substring(0, $mark.Value.IndexOf("@'") + 2)
    $stamped = $text.Replace($mark.Value, $opening + $nl + $pem.Replace("`n", $nl) + $nl + "'@")
    $keyed = Join-Path $work 'install.ps1'
    [System.IO.File]::WriteAllText($keyed, $stamped)

    # The release served on 127.0.0.1.
    $portFile = Join-Path $work 'port'
    $serve = Join-Path $work 'serve.py'
    [System.IO.File]::WriteAllText($serve, @'
import functools, http.server, os, sys
handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
with open(sys.argv[2] + ".part", "w") as f:
    f.write(str(server.server_address[1]))
os.rename(sys.argv[2] + ".part", sys.argv[2])
server.serve_forever()
'@)
    $server = Start-Process -FilePath $python.Path -ArgumentList @("`"$serve`"", "`"$www`"", "`"$portFile`"") -PassThru -WindowStyle Hidden
    for ($i = 0; -not (Test-Path -LiteralPath $portFile); $i++) {
        if ($i -gt 100) { throw 'the file server did not start' }
        Start-Sleep -Milliseconds 100
    }
    $port = [System.IO.File]::ReadAllText($portFile).Trim()

    # install.ps1 with the key, and its GitHub address turned to the releases here laid out as GitHub lays them out:
    # signed (gh) and unsigned (gh-u).
    $github = "`$releases = 'https://github.com/Binchitects/code-arena/releases'"
    Check 'install.ps1 names GitHub once' (([regex]::Matches($stamped, [regex]::Escape($github))).Count -eq 1)
    $keyedGh = Join-Path $work 'install-gh.ps1'
    [System.IO.File]::WriteAllText($keyedGh, $stamped.Replace($github, "`$releases = 'http://127.0.0.1:$port/gh'"))
    $keyedGhU = Join-Path $work 'install-gh-u.ps1'
    [System.IO.File]::WriteAllText($keyedGhU, $stamped.Replace($github, "`$releases = 'http://127.0.0.1:$port/gh-u'"))

    # $folder: the mirror's folder, or '' for GitHub's address in $file.
    function Install-From([string]$folder, [string]$into, [string]$file) {
        $ErrorActionPreference = 'Continue'
        if ($folder) { $env:CODE_ARENA_MIRROR = "http://127.0.0.1:$port/$folder" } else { $env:CODE_ARENA_MIRROR = $null }
        $env:CODE_ARENA_INSTALL_DIR = Join-Path $work $into
        $env:CODE_ARENA_PLATFORM = 'win-x64'
        $env:CODE_ARENA_NO_MODIFY_PATH = '1'
        $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $file 2>&1 | Out-String
        $code = $LASTEXITCODE
        Write-Host ($out -replace '(?m)^', '      | ')
        return @{ Code = $code; Out = $out; Dir = $env:CODE_ARENA_INSTALL_DIR }
    }

    $r = Install-From 'signed' 'a' $keyed
    Check 'a release signed with the key is installed' ($r.Code -eq 0 -and (Test-Path -LiteralPath (Join-Path $r.Dir 'code-arena.exe')))
    Check '  saying it was checked' ($r.Out -match "signed with Code Arena's release key")
    $r = Install-From 'nosig' 'b' $keyed
    Check "a mirror's release with no signature is refused" ($r.Code -eq 1 -and $r.Out -match 'has no SHA256SUMS.sig')
    Check '  and nothing is installed' (-not (Test-Path -LiteralPath (Join-Path $r.Dir 'code-arena.exe')))
    $r = Install-From 'badsig' 'c' $keyed
    Check "a release signed with another key is refused" ($r.Code -eq 1 -and $r.Out -match "not signed with Code Arena's release key")
    Check '  and nothing is installed' (-not (Test-Path -LiteralPath (Join-Path $r.Dir 'code-arena.exe')))
    $r = Install-From 'signed' 'd' (Join-Path $here 'install.ps1')
    Check 'an install.ps1 with no key installs as before, saying so' ($r.Code -eq 0 -and $r.Out -match 'carries no release key')

    $r = Install-From '' 'g1' $keyedGh
    Check "GitHub's release signed with the key is installed" ($r.Code -eq 0 -and $r.Out -match "signed with Code Arena's release key")
    $r = Install-From '' 'g2' $keyedGhU
    Check "GitHub's release with no signature is refused" ($r.Code -eq 1 -and $r.Out -match 'CODE_ARENA_ALLOW_UNSIGNED')
    Check '  and nothing is installed' (-not (Test-Path -LiteralPath (Join-Path $r.Dir 'code-arena.exe')))
    $env:CODE_ARENA_ALLOW_UNSIGNED = '1'
    $r = Install-From '' 'g3' $keyedGhU
    Check '  with CODE_ARENA_ALLOW_UNSIGNED it is installed, saying the signature was not checked' ($r.Code -eq 0 -and $r.Out -match 'signature is not checked')
    $r = Install-From 'nosig' 'g4' $keyed
    Check "  but a mirror's release with no signature is still refused" ($r.Code -eq 1 -and -not (Test-Path -LiteralPath (Join-Path $r.Dir 'code-arena.exe')))
    $env:CODE_ARENA_ALLOW_UNSIGNED = $null

    # A code-arena.exe 2.0.0 installed (a stand-in that prints its version as the real one does).
    $fake = Join-Path $work 'fake.exe'
    Add-Type -TypeDefinition 'public static class FakeCodeArena { public static void Main() { System.Console.WriteLine("code-arena 2.0.0"); } }' -OutputAssembly $fake -OutputType ConsoleApplication
    $newer = Join-Path $work 'e'
    New-Item -ItemType Directory -Path $newer | Out-Null
    Copy-Item -LiteralPath $fake -Destination (Join-Path $newer 'code-arena.exe')
    $r = Install-From 'signed' 'e' $keyed
    Check 'the latest release older than the code-arena.exe installed is refused' ($r.Code -eq 1 -and $r.Out -match "CODE_ARENA_VERSION = '1.6.0'")
    Check '  and the one installed is left' ((Get-FileHash -LiteralPath (Join-Path $newer 'code-arena.exe')).Hash -eq (Get-FileHash -LiteralPath $fake).Hash)
    $env:CODE_ARENA_VERSION = '1.6.0'
    $r = Install-From 'signed' 'e' $keyed
    $env:CODE_ARENA_VERSION = $null
    Check '  named by CODE_ARENA_VERSION, it is installed' ($r.Code -eq 0 -and [System.IO.File]::ReadAllText((Join-Path $newer 'README.txt')) -eq "1.6.0`n")
} finally {
    if ($server) { Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failed -ne 0) {
    Write-Host "$failed failed"
    exit 1
}
Write-Host 'all passed'
