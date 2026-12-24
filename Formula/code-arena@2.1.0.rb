# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT210 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.1.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.1.0/code-arena-2.1.0-osx-arm64.tar.gz"
      sha256 "72565c393ae7aeb973090fcf946f3861f1ce03537fbe414100eccb06da18dde5"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.1.0/code-arena-2.1.0-osx-x64.tar.gz"
      sha256 "6f22e098757f226c5657155b31158be28a10cd13d965f6f46e415b1c94291b14"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.1.0/code-arena-2.1.0-linux-arm64.tar.gz"
      sha256 "0bcf8b6bdc7a6533b9fe8f79e2479a10e3c5db8c74cd58e684eaf5fa851cf9bb"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.1.0/code-arena-2.1.0-linux-x64.tar.gz"
      sha256 "69e4e63487ff2c01fd299de85ad591b229f20ed5420d930cd1fa3a5b5d92d072"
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
