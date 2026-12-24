# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT280 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.8.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.8.0/code-arena-2.8.0-osx-arm64.tar.gz"
      sha256 "edc21842e32ded131848d69b12ffd8f3d2df50bcf12b5e0c5a9751b1d36b8a5b"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.8.0/code-arena-2.8.0-osx-x64.tar.gz"
      sha256 "3aa1113bf7c075d2818939a08525eb93344eef1ffe01021858b372f6f0663ec8"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.8.0/code-arena-2.8.0-linux-arm64.tar.gz"
      sha256 "d6d8f200c56b9d7e2be752661fa71fdb053073e4ca7d94b70e0e76cb1544f1ed"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.8.0/code-arena-2.8.0-linux-x64.tar.gz"
      sha256 "d66d9209d059825a9795b5698e971ff077897ba7b31f4093a7df5ac89922bf46"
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
