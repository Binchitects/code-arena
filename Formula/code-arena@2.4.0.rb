# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT240 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.4.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.0/code-arena-2.4.0-osx-arm64.tar.gz"
      sha256 "c3a92928bbe82011745235cd7e63677d4eb54ba91a78cae49dc686dee87f2622"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.0/code-arena-2.4.0-osx-x64.tar.gz"
      sha256 "c0bf02747c560463cae7e62589989771f5a60d0634d047cccefaac03880e32fa"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.0/code-arena-2.4.0-linux-arm64.tar.gz"
      sha256 "ff189ac91dff8c13747251b86a731c0fae5c076cf180257ea717a4ed2aa5cbd9"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.0/code-arena-2.4.0-linux-x64.tar.gz"
      sha256 "03082ce3e3d645ff5dd09a9382b4f79aa5a633d1acf2ce463d5feb457aeed4ec"
    end
  end

  def install
    bin.install "code-arena"
    bin.install "code-arena-ide" if File.exist?("code-arena-ide")
    prefix.install "README.txt" if File.exist?("README.txt")
  end

  def caveats
    <<~EOS
      Code Arena was installed by Homebrew: update it with `brew upgrade code-arena`
      (`code-arena update` does not replace Homebrew's files).
      To add it to your applications (Code Arena.app on macOS; the menu and file managers on Linux), run
      `code-arena install`: Homebrew may not write in your home. Run `code-arena uninstall` before `brew uninstall`.
      Sign in: code-arena login --url https://YOUR-ARENA
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/code-arena --version")
  end
end
