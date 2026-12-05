cask "runline" do
  version "0.1.0"
  sha256 "1500451d61930a2d5e5c04650684e49ef3fe447d04593bac8fbe35c080f84c9d"

  url "https://github.com/muhammadwildanskyyy/runline/releases/download/v#{version}/Runline-v#{version}-arm64.zip",
      verified: "github.com/muhammadwildanskyyy/runline/"
  name "Runline"
  desc "macOS notch HUD and CLI for local runtime and CI pipeline monitoring"
  homepage "https://github.com/muhammadwildanskyyy/runline"

  depends_on arch: :arm64
  depends_on macos: ">= :sonoma"

  app "Runline.app"
  binary "#{appdir}/Runline.app/Contents/MacOS/runline-cli", target: "runline"

  # The app and CLI are ad-hoc signed (no Developer ID / notarization), so the
  # downloaded archive arrives with the quarantine flag. Clear it automatically
  # so a single `brew install --cask` results in a runnable app.
  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", "#{appdir}/Runline.app"],
                   sudo: false
  end

  zap trash: [
    "~/Library/LaunchAgents/com.runline.agent.plist",
    "~/Library/Application Support/Runline",
    "~/Library/Logs/Runline",
    "~/Library/Caches/com.runline.app",
    "~/Library/Preferences/com.runline.app.plist",
    "~/Library/Saved Application State/com.runline.app.savedState",
    "~/.config/runline",
  ]

  caveats <<~EOS
    Runline is ad-hoc signed rather than Developer ID signed/notarized. If macOS
    still blocks the app after installation, clear the quarantine flag manually:

      xattr -dr com.apple.quarantine /Applications/Runline.app

    Because the ad-hoc signature changes between releases, macOS may ask you to
    re-grant Accessibility or Automation permissions after upgrading Runline.
  EOS
end
