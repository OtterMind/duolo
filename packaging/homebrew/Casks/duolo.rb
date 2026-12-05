# Homebrew cask for the OtterMind/homebrew-duolo tap (`brew install --cask ottermind/duolo/duolo`).
# Copy it into the tap and bump `version` / `sha256` on each release; see docs/install-channels.md.
# Needs Duolo 0.2.16 or later: older apps don't act as the command line when run through the `duolo` link.
cask "duolo" do
  version "0.2.16"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://github.com/OtterMind/duolo/releases/download/v#{version}/Duolo_#{version}_universal.dmg",
      verified: "github.com/OtterMind/duolo/"
  name "Duolo"
  desc "Run coding agents side by side, each in its own git worktree"
  homepage "https://duolo.io/"

  livecheck do
    url :url
    strategy :github_latest
  end

  # The app updates itself between brew upgrades.
  auto_updates true
  depends_on macos: ">= :monterey"

  app "Duolo.app"
  # The app binary acts as the command line when run as `duolo`.
  binary "#{appdir}/Duolo.app/Contents/MacOS/Duolo", target: "duolo"

  # Only with `brew uninstall --zap`: also removes tasks, settings and accounts.
  zap trash: [
    "~/.duolo",
    "~/Library/Application Support/io.duolo.desktop",
    "~/Library/Caches/io.duolo.desktop",
    "~/Library/Saved Application State/io.duolo.desktop.savedState",
    "~/Library/WebKit/io.duolo.desktop",
  ]
end
