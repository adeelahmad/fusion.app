# Homebrew formula for the fusion command line, Mac (Apple silicon) and Linux (x86-64, glibc 2.39 or newer).
# The Mac app is the cask (Casks/fusion.rb). scripts/brew.sh updates version and sha256 per release.
#   brew tap adeelahmad/fusion https://github.com/adeelahmad/fusion.app
#   brew install adeelahmad/fusion/fusion
class Fusion < Formula
  desc "Local-first archive of your recordings, documents and pictures"
  homepage "https://fusion.app.adeelahmad.net/"
  version "0.6.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/fusion-macOS-ARM64.tar.gz"
      sha256 "4c0effd1f85f732f2c7070a7c537301a92f10c67fd5aa9d89f8585d863ba57e3"
    end
  end
  on_linux do
    on_intel do
      url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/fusion-Linux-X64.tar.gz"
      sha256 "97fbf0b501cb2fff48b005f0c0902f6d80fa9a417eb377676567f99853221970"
    end
  end


  def install
    # fusion loads its bundled libraries from its own folder, so they stay together in libexec
    libexec.install Dir["*"]
    bin.install_symlink libexec/"fusion"
  end

  service do
    run [opt_bin/"fusion", "serve"]
    keep_alive true
    log_path var/"log/fusion.log"
    error_log_path var/"log/fusion.log"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/fusion --version")
  end
end
