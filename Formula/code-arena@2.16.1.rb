# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT2161 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.16.1"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.16.1/code-arena-2.16.1-osx-arm64.tar.gz"
      sha256 "92fa4fd7fd867f276c4881bb5954c02addb1931aca7e2cbb674238f9a4144d2a"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.16.1/code-arena-2.16.1-osx-x64.tar.gz"
      sha256 "929d686f2fee7fbf134147c7048e433a638f0fb6fe07e54070c5e4846ea405da"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.16.1/code-arena-2.16.1-linux-arm64.tar.gz"
      sha256 "667df7f23cca973771dcb6de9db8e3294cbb5b90678801c11e71984f7895f47e"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.16.1/code-arena-2.16.1-linux-x64.tar.gz"
      sha256 "952a05807df634bf6b776e2b47208d87bfcd5cb3e4e695894954956ce8f1e0ed"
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
