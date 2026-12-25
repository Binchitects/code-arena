# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT290 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.9.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.9.0/code-arena-2.9.0-osx-arm64.tar.gz"
      sha256 "32971729a8d1a6381871bd8c4d8fec52c2501345c9f10adc858d8703e54a5519"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.9.0/code-arena-2.9.0-osx-x64.tar.gz"
      sha256 "aa9c4d10d0216fa8c66275b4b0889b0ea6a98e2158685f3a3d471c8fc6b84812"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.9.0/code-arena-2.9.0-linux-arm64.tar.gz"
      sha256 "29422e3bebe9c1b1b2c7d15df8d3cb044590a08796746da86579cdcd8a0718fb"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.9.0/code-arena-2.9.0-linux-x64.tar.gz"
      sha256 "b69b792ad3771922c2df0e17575ff6f7eefe2ef1f71b26ef652ac136c94ef778"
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
