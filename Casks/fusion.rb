# Homebrew cask for Fusion.app (docs/install.md#homebrew). scripts/brew.sh updates version and sha256 per release.
#   brew tap adeelahmad/fusion https://github.com/adeelahmad/fusion.app
#   brew install --cask adeelahmad/fusion/fusion
cask "fusion" do
  version "0.4.0"
  sha256 "4d79c496e02f6019669c26c25d6b91db47a92828dc5f6a948fd44156af90dd2a"

  url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/Fusion-#{version}-macOS-ARM64.dmg"
  name "Fusion"
  desc "Local-first archive of your recordings, documents and pictures"
  homepage "https://fusion.app.adeelahmad.net/"

  livecheck do
    url "https://github.com/adeelahmad/fusion.app/releases"
    regex(%r{/releases/tag/v?(\d+(?:\.\d+)+)}i)
  end

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Fusion.app"
  binary "#{appdir}/Fusion.app/Contents/MacOS/fusion"

  # The alpha is ad-hoc signed, not notarised (docs/install-macos.md): without this, macOS refuses to open it.
  # Same as install.sh: clear the flag on this app only. (Homebrew 7 form, checked with brew style 7.0.20.)
  postflight_steps do
    run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "{{appdir}}/Fusion.app"], must_succeed: false
  end

  caveats <<~TEXT
    Fusion keeps your library and settings when you uninstall it; `brew uninstall --cask fusion` removes only the app.
    Use the cask or the formula (adeelahmad/fusion/fusion), not both: each puts `fusion` on your PATH.
  TEXT
end
