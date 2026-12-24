# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT241 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.4.1"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.1/code-arena-2.4.1-osx-arm64.tar.gz"
      sha256 "d5da0c7538d49aceda39b8374fdd75382aeb06c5860a39e6ff4f92ad067c91eb"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.1/code-arena-2.4.1-osx-x64.tar.gz"
      sha256 "6a3f2c4883c0796dba3080340d2f3e2d63bc9fffb3392b580707d6dbeffbfe8f"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.1/code-arena-2.4.1-linux-arm64.tar.gz"
      sha256 "caf50a7019894b5e9cab579b8ace0c960cd4a834f6ecfd27e90e45ff65236975"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.1/code-arena-2.4.1-linux-x64.tar.gz"
      sha256 "a39d8c3c3cace965e8141a6d560c5399d9096ad0154d45b264493e9d8d361c9f"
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
