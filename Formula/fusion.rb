# Homebrew formula for the fusion command line, Mac (Apple silicon) and Linux (x86-64, glibc 2.39 or newer).
# The Mac app is the cask (Casks/fusion.rb). scripts/brew.sh rewrites version and sha256 on each release.
#   brew tap adeelahmad/fusion https://github.com/adeelahmad/fusion.app
#   brew install adeelahmad/fusion/fusion
class Fusion < Formula
  desc "Local-first archive of your recordings, documents and pictures, with people at the hub"
  homepage "https://fusion.app.adeelahmad.net/"
  version "0.1.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/fusion-macOS-ARM64.tar.gz"
      sha256 "a1edc1180af91c257360c1ed4832b5c0f3ac35b52c73fbee6c6ce67d7b128aca"
    end
  end
  on_linux do
    on_intel do
      url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/fusion-Linux-X64.tar.gz"
      sha256 "e2981e2c56fc8625f5dda17c5f6ac2ba5804751887a215ab93e48ee60ec09285"
    end
  end

  livecheck do
    url "https://github.com/adeelahmad/fusion.app/releases"
    regex(%r{/releases/tag/v?(\d+(?:\.\d+)+)}i)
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
