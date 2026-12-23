# Code Arena's formula for the tap Binchitects/homebrew-tap (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the static build, which runs on any glibc or musl.
class CodeArenaAT220 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.2.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.2.0/code-arena-2.2.0-osx-arm64.tar.gz"
      sha256 "18a20d5281ab2888992d254027e2cc8d015485b95d8fc38caa01a2ab8fc0a82b"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.2.0/code-arena-2.2.0-osx-x64.tar.gz"
      sha256 "9648991d8f0e56079d3ae91f5b504c5667652eb0072cf30774d9a0f5401b854a"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.2.0/code-arena-2.2.0-linux-arm64-static.tar.gz"
      sha256 "d87bfb442fae40d42552279b89ac9830d17c71734876a13374d0a6bad576de39"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.2.0/code-arena-2.2.0-linux-x64-static.tar.gz"
      sha256 "d92ffb26c20816457412604afff34ae9e77398b27be9f3ceaaad3ccbf53c8b87"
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
      Sign in: code-arena login --url https://YOUR-ARENA
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/code-arena --version")
  end
end
