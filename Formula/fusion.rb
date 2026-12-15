# Homebrew formula for the fusion command line, Mac (Apple silicon) and Linux (x86-64, glibc 2.39 or newer).
# The Mac app is the cask (Casks/fusion.rb). scripts/brew.sh updates version and sha256 per release.
#   brew tap adeelahmad/fusion https://github.com/adeelahmad/fusion.app
#   brew install adeelahmad/fusion/fusion
class Fusion < Formula
  desc "Local-first archive of your recordings, documents and pictures"
  homepage "https://fusion.app.adeelahmad.net/"
  version "0.4.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/fusion-macOS-ARM64.tar.gz"
      sha256 "b18cdf16d9cdc1d9df273bbe9e7116baa4f44e1471f52bc210956ceaac34ec54"
    end
  end
  on_linux do
    on_intel do
      url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/fusion-Linux-X64.tar.gz"
      sha256 "e0e64d52ac541662a3df895208f9132f5280622ee4a18a1e89c23632d3eeaaf2"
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
