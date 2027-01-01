# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT2160 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.16.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.16.0/code-arena-2.16.0-osx-arm64.tar.gz"
      sha256 "aaef41cd7af45e0887da9c6a70887e4cfd6502efc8c398645da0547638c0b781"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.16.0/code-arena-2.16.0-osx-x64.tar.gz"
      sha256 "8eb137e2d8daa37392e25df7e0095668f7c0ee445d1bb4302fbba253e2584787"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.16.0/code-arena-2.16.0-linux-arm64.tar.gz"
      sha256 "47749ef35fd5913b0df6ec43fb8252436a4230c63b4a353d3ba219a6a7912d05"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.16.0/code-arena-2.16.0-linux-x64.tar.gz"
      sha256 "5a550cf2d1d164733c697eb6c44f96e84260b4928d5695563696d206d20d9c1e"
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
