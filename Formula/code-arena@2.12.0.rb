# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT2120 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.12.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.12.0/code-arena-2.12.0-osx-arm64.tar.gz"
      sha256 "c51455fe9464243969499639400bac33ad84aa01766b943891387196114cc824"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.12.0/code-arena-2.12.0-osx-x64.tar.gz"
      sha256 "4b22ee3367c94c5aecee6e1a0337c62cfb95ec83fd47cd2c0bc59353fdd3ad02"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.12.0/code-arena-2.12.0-linux-arm64.tar.gz"
      sha256 "a0a2da54a7f99f467ef28db0f593c2f69f94519e688ee53a1a26781791ec4392"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.12.0/code-arena-2.12.0-linux-x64.tar.gz"
      sha256 "5cb30e02ea5a0589d8c97f87fcd9f4e1bd15a6628724f30d791e5a4370411372"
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
