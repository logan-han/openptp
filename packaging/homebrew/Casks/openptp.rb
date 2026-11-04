cask "openptp" do
  version "0.1.0"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://github.com/logan-han/openptp/releases/download/v#{version}/OpenPTP_#{version}_universal.dmg"
  name "OpenPTP"
  desc "Move, cull and crop photos on PTP/MTP cameras over USB"
  homepage "https://github.com/logan-han/openptp"

  livecheck do
    url :url
    strategy :github_latest
  end

  # OpenPTP installs its own updates (Settings > About, and a check once a day).
  auto_updates true
  # OpenPTP needs macOS 11 (Big Sur) or later; every macOS Homebrew still runs on is newer.
  depends_on :macos

  app "OpenPTP.app"

  zap trash: [
    "~/Library/Application Support/life.han.openptp",
    "~/Library/Caches/life.han.openptp",
    "~/Library/HTTPStorages/life.han.openptp",
    "~/Library/Logs/life.han.openptp",
    "~/Library/Preferences/life.han.openptp.plist",
    "~/Library/Saved Application State/life.han.openptp.savedState",
    "~/Library/WebKit/life.han.openptp",
  ]

  caveats <<~EOS
    OpenPTP isn't notarised by Apple, so macOS stops it the first time it opens.
    To allow it, once:
      1. Open OpenPTP and click Done when macOS says it can't verify it.
      2. Open System Settings > Privacy & Security, click Open Anyway next to the
         message about OpenPTP, and confirm with your password or Touch ID.
    OpenPTP updates itself after that.
  EOS
end
