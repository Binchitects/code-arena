# Code Arena's formula for the tap, which is this repository (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the build with the window (glibc 2.35 or later).
class CodeArenaAT2100 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.10.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.10.0/code-arena-2.10.0-osx-arm64.tar.gz"
      sha256 "adaee9429fdef1958903e92c332da279a6f33f3089b6280c6a2b4a798a3adaaf"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.10.0/code-arena-2.10.0-osx-x64.tar.gz"
      sha256 "d7859297233ebc915758536f3309dfd8c99083b2ab57c1116b3358eb7041acd4"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.10.0/code-arena-2.10.0-linux-arm64.tar.gz"
      sha256 "052b4b31ddf4fb90429e1aae6938b78d4193cbfa8bb2fd0753046e14288709e5"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.10.0/code-arena-2.10.0-linux-x64.tar.gz"
      sha256 "a95c753fc6d9a1f06a9e02b4114f9ab1d3535c5af0bc8939830ba6d97cb0eaa8"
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
