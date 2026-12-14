# Homebrew cask for Fusion.app (docs/install.md#homebrew). scripts/brew.sh rewrites version and sha256 on each release.
#   brew tap adeelahmad/fusion https://github.com/adeelahmad/fusion.app
#   brew install --cask adeelahmad/fusion/fusion
cask "fusion" do
  version "0.1.0"
  sha256 "07674d2a424d065604d2b90f7078dd72a627cd15aa8ad7b697fa0e0c019778f3"

  url "https://github.com/adeelahmad/fusion.app/releases/download/v#{version}/Fusion-#{version}-macOS-ARM64.dmg"
  name "Fusion"
  desc "Local-first archive of your recordings, documents and pictures, with people at the hub"
  homepage "https://fusion.app.adeelahmad.net/"

  livecheck do
    url "https://github.com/adeelahmad/fusion.app/releases"
    regex(%r{/releases/tag/v?(\d+(?:\.\d+)+)}i)
  end

  depends_on arch: :arm64
  depends_on macos: ">= :ventura"
  conflicts_with formula: "adeelahmad/fusion/fusion"

  app "Fusion.app"
  binary "#{appdir}/Fusion.app/Contents/MacOS/fusion"

  # The alpha is ad-hoc signed, not notarised (docs/install-macos.md): without this, macOS refuses to open it.
  postflight do
    system_command "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "#{appdir}/Fusion.app"], sudo: false
  end

  zap trash: [
    "~/Library/Application Support/local.pytts.desktop",
    "~/Library/Caches/local.pytts.desktop",
    "~/Library/Preferences/local.pytts.desktop.plist",
    "~/Library/Saved Application State/local.pytts.desktop.savedState",
  ]
end
