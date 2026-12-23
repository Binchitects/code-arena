# Code Arena's formula for the tap Binchitects/homebrew-tap (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the static build, which runs on any glibc or musl.
class CodeArenaAT230 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.3.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.3.0/code-arena-2.3.0-osx-arm64.tar.gz"
      sha256 "0018c409971e99708e682f90701045d8d57127ea49dd7c6f8075b7a94a8628ee"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.3.0/code-arena-2.3.0-osx-x64.tar.gz"
      sha256 "ab7574d4ab12d4e7a1eabd2dfa13136d626f00772a2d0bb3e2036e0642e990ed"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.3.0/code-arena-2.3.0-linux-arm64-static.tar.gz"
      sha256 "ec5aaf792ef658fa4e91be9606c5757b0fc4a12965818b736a3ba7bbfe365a76"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.3.0/code-arena-2.3.0-linux-x64-static.tar.gz"
      sha256 "650dc2627864293e83ab0305adc6c73ac9ec7452d973f7953930677eacb59354"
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
