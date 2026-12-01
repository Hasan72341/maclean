cask "maclean" do
  version "0.4.0"
  sha256 "27ec96080206e84fa4b448d27b7177cbd8d4d0607f141d701108ccaf5134e0ab"

  url "https://github.com/hasan72341/maclean/releases/download/v0.4.0/MacLean-0.4.0.tar.xz"
  name "MacLean"
  desc "Safe macOS cleaner, app uninstaller and Homebrew manager"
  homepage "https://github.com/hasan72341/maclean"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "MacLean.app"

  uninstall launchctl: "xyz.nyora.maclean.monitor",
            quit:      "xyz.nyora.maclean",
            delete:    "~/Library/LaunchAgents/xyz.nyora.maclean.monitor.plist"

  zap trash: [
    "~/Library/Application Support/MacLean",
    "~/Library/Caches/xyz.nyora.maclean",
    "~/Library/Preferences/xyz.nyora.maclean.plist",
    "~/Library/Logs/MacLeanMonitor.err",
    "~/Library/Logs/MacLeanMonitor.out",
  ]
end
