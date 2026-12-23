# Code Arena's formula for the tap Binchitects/homebrew-tap (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the static build, which runs on any glibc or musl.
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
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.1/code-arena-2.4.1-linux-arm64-static.tar.gz"
      sha256 "22f655c7aaa062623011c3a98654a36a95f10596e19ce70188a1cb973324a11a"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.4.1/code-arena-2.4.1-linux-x64-static.tar.gz"
      sha256 "e3528c457ff51211359e4812b1816a78c99c16e955dd0a5774c1029f42d7c386"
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
