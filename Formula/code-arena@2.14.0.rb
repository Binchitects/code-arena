# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT2140 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.14.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.14.0/code-arena-2.14.0-osx-arm64.tar.gz"
      sha256 "36c5bbc319316031cc37d7fcba374f142f6a96a593eef04039f925cdb8cd9b5a"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.14.0/code-arena-2.14.0-osx-x64.tar.gz"
      sha256 "1c4ece53788c8c190aa2c363ddabebe91bd8f421e9e6ddaca6dbaf085cdcbf51"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.14.0/code-arena-2.14.0-linux-arm64.tar.gz"
      sha256 "d1af53dd4d26fb58ad0cd1125e9dc0587f2acd4f8d11d729bea3dd897d7fe867"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.14.0/code-arena-2.14.0-linux-x64.tar.gz"
      sha256 "80394720db9fcae6d52c5e1cee8afab6fb5b5b9e830acfb658a4683bd5e753a3"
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
