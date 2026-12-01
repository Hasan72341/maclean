cask "maclean" do
  version "0.3.7"
  sha256 "34d6370c050d28de2fb585858c71dbbced2455355f78f5af20f4744c640bb362"

  url "https://github.com/hasan72341/maclean/releases/download/v0.3.7/MacLean-0.3.7.tar.xz"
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
