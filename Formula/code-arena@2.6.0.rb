# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT260 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.6.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.6.0/code-arena-2.6.0-osx-arm64.tar.gz"
      sha256 "bcbdcf3926dc47ae39e23ddbaea515549453aa750f25e47e439c38d1198e3144"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.6.0/code-arena-2.6.0-osx-x64.tar.gz"
      sha256 "0c30f8899268933a951a122044d693e56181b69b8913af8308de41d1a38df4d2"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.6.0/code-arena-2.6.0-linux-arm64.tar.gz"
      sha256 "f7afd8e377f103bfac082838f33e7a52aa638df9b4cff674bb86b780639384dd"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.6.0/code-arena-2.6.0-linux-x64.tar.gz"
      sha256 "44f109efef0e7bb60328cca031e0bc6d342bcfc529bf68f8207645c10ed2a73b"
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
