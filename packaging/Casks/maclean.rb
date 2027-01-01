cask "maclean" do
  version "0.5.0"
  sha256 "d206c4238d81733bd658f976694f058f96ab93fcbd83bd497176efb3a863e2cd"

  url "https://github.com/hasan72341/maclean/releases/download/v0.5.0/MacLean-0.5.0.tar.xz"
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
