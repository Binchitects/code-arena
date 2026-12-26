# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT2121 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.12.1"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.12.1/code-arena-2.12.1-osx-arm64.tar.gz"
      sha256 "73e08b00876bc09072a379e35816f29c6c0f2144cf2b6adf0849c26313fc09d5"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.12.1/code-arena-2.12.1-osx-x64.tar.gz"
      sha256 "314b205bf200b15b8de8a97bdd1f3d9ef0a0a6d4c0c871b1f6333bbd62889597"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.12.1/code-arena-2.12.1-linux-arm64.tar.gz"
      sha256 "35ffbf1a3b68f4927c54713b01b7b56c73e8194b5a4cdd5987a34930ad4a1729"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.12.1/code-arena-2.12.1-linux-x64.tar.gz"
      sha256 "2505677ac00ae495eb9640fedbba007c940f56015f9dc0a04176c7de2b777680"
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
