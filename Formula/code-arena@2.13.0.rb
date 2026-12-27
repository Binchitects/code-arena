# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT2130 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.13.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.13.0/code-arena-2.13.0-osx-arm64.tar.gz"
      sha256 "f57693e18e8d0133026d29679fbfa8f76910693b04145484eecad8417493e24c"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.13.0/code-arena-2.13.0-osx-x64.tar.gz"
      sha256 "9e316c8f378b4711dd130847bd4cba4f9b1c03c72cc6f4d89ab8b0660a1ddc23"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.13.0/code-arena-2.13.0-linux-arm64.tar.gz"
      sha256 "37ebe34fba2be2b6eba887a8bce1313d050e0425f4017f65edca543620358741"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.13.0/code-arena-2.13.0-linux-x64.tar.gz"
      sha256 "6639557a8169f3f7d93b7f7f005500e7e1a3ae58e5dc1742aa305b5203add157"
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
