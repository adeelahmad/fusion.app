# Homebrew formula for the fusion command line, Mac (Apple silicon) and Linux (x86-64, glibc 2.39 or newer).
# The Mac app is the cask (Casks/fusion.rb). scripts/brew.sh updates version and sha256 per release.
#   brew tap adeelahmad/fusion https://github.com/adeelahmad/fusion.app
#   brew install adeelahmad/fusion/fusion
class Fusion < Formula
  desc "Local-first archive of your recordings, documents and pictures"
  homepage "https://fusion.app.adeelahmad.net/"
  version "0.5.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/fusion-macOS-ARM64.tar.gz"
      sha256 "dca3254edabbf57a9a10f62b6793ef801944aa41123bfe02edb97ca263cda4c8"
    end
  end
  on_linux do
    on_intel do
      url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/fusion-Linux-X64.tar.gz"
      sha256 "3ad365c5f8ec15c6b473fc86fe3850f3baccda919d1c59691e44fb8822429cba"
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
