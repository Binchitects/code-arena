# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT2150 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.15.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.15.0/code-arena-2.15.0-osx-arm64.tar.gz"
      sha256 "8c676b19123e1a238bddc1064975954de2a4cd88dd8766576cc086dc1794d278"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.15.0/code-arena-2.15.0-osx-x64.tar.gz"
      sha256 "ceafe0936767a4be1743d8a62932eabeef3095827d888ad7a5045d6533c8bd6e"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.15.0/code-arena-2.15.0-linux-arm64.tar.gz"
      sha256 "64287c28355dbbfb7e98814b6b0bc649b7b217249d47fa8468dec23f79e9fea0"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.15.0/code-arena-2.15.0-linux-x64.tar.gz"
      sha256 "8eb2e95eb89c90f1c7f345131d6a9be2423d468b947b1e26a284c5c6a79c32df"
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
