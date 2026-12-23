# Code Arena's formula for the tap Binchitects/homebrew-tap (Formula/code-arena.rb). Made by
# scripts/package-manifests.sh from packaging/homebrew/. Linux takes the static build, which runs on any glibc or musl.
class CodeArenaAT250 < Formula
  desc "Farzan Arena's coding agent, for the terminal and an IDE"
  homepage "https://github.com/Binchitects/code-arena"
  version "2.5.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.5.0/code-arena-2.5.0-osx-arm64.tar.gz"
      sha256 "cead9a833ca024971b7abd8564ff3ca59d553122ae315e23b5512bf83f3aac88"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.5.0/code-arena-2.5.0-osx-x64.tar.gz"
      sha256 "d1bbe6c406e93f705d84e415d6b3a7538701767085d792d5d080b36154b66f32"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.5.0/code-arena-2.5.0-linux-arm64-static.tar.gz"
      sha256 "a8397395bb6357386ffce921e5d8c955576e065e98e86a6813ff2c7c6db36c37"
    end
    on_intel do
      url "https://github.com/Binchitects/code-arena/releases/download/v2.5.0/code-arena-2.5.0-linux-x64-static.tar.gz"
      sha256 "7781be1e1e83ffa2ec9545fffb525c073ceedc811b797a5a1a8b7b7b6326ee2d"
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
