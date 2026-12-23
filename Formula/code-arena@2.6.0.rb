# Code Arena's formula for the tap Binchitects/homebrew-tap (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the static build, which runs on any glibc or musl.
class CodeArenaAT260 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.6.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.6.0/code-arena-2.6.0-osx-arm64.tar.gz"
      sha256 "bcbdcf3926dc47ae39e23ddbaea515549453aa750f25e47e439c38d1198e3144"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.6.0/code-arena-2.6.0-osx-x64.tar.gz"
      sha256 "0c30f8899268933a951a122044d693e56181b69b8913af8308de41d1a38df4d2"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.6.0/code-arena-2.6.0-linux-arm64-static.tar.gz"
      sha256 "a8f1e973b13fe6eda98ff197f4565c36f480408d82242827115cbff781a61132"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.6.0/code-arena-2.6.0-linux-x64-static.tar.gz"
      sha256 "b9d2937c4147cc6fc50abd23151af4a63d8aaee5d3eb1bc67729261724654ae9"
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
