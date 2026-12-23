# Code Arena's formula for the tap Binchitects/homebrew-tap (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the static build, which runs on any glibc or musl.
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
      url "https://github.com/Binchitects/code-arena/releases/download/v2.1.0/code-arena-2.1.0-linux-arm64-static.tar.gz"
      sha256 "23a0dba00165b554a0b08453fb660b088bf8a1b74599aee13a9d2fc26867b4de"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.1.0/code-arena-2.1.0-linux-x64-static.tar.gz"
      sha256 "f4dd9d8b7591e544c355b70cfd48f9d0bd60f0e4087e701097e589ad2e931d61"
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
