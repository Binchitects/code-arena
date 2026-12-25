# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT2110 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.11.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.11.0/code-arena-2.11.0-osx-arm64.tar.gz"
      sha256 "4eec3e86654d230ca60c993a6e7cef06d4bffd1312d1fc7d3a70386cbbdd7989"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.11.0/code-arena-2.11.0-osx-x64.tar.gz"
      sha256 "e1a6234aea85b0f18298ccd4b503a642f30eb12ba4a3da9732bf8d387ff4fdff"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.11.0/code-arena-2.11.0-linux-arm64.tar.gz"
      sha256 "9859fae4e129a68cce5a17d478943035881c51dc8c48d587c2eb3518e22907f0"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.11.0/code-arena-2.11.0-linux-x64.tar.gz"
      sha256 "01d9c686585f75028391105e0d3dc0d6b2adcdb0ac91aeffeddd65ade053f5e6"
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
