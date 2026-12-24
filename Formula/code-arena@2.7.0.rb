# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT270 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.7.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.7.0/code-arena-2.7.0-osx-arm64.tar.gz"
      sha256 "7cb39d45f4a4f87d3a6c3031f3667a665b3e3942b8314f6857b0d03f4f8f25f2"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.7.0/code-arena-2.7.0-osx-x64.tar.gz"
      sha256 "0ec07a38fcb552728a0f7d9aeda4fcb22a13955ef09e3f8022a08b126f0b2883"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.7.0/code-arena-2.7.0-linux-arm64.tar.gz"
      sha256 "0cd4a44006aaebafa95285fc8fc0a3d6df8fc36d5dd192693c8eb3dc520e009f"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.7.0/code-arena-2.7.0-linux-x64.tar.gz"
      sha256 "8e53f0abe42919e2840ef3c00aec1bad06c267e6e7ed74c3f20647c12f65a0e0"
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
