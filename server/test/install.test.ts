// The one-line installer (server/site/install.sh) against a fake release on disk (file:// URLs): it installs the app
// for this system (macOS or Linux), sets up the `duolo` command, verifies checksums, and uninstalls cleanly.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { afterEach, beforeEach, describe, expect, it } from "vitest";

const script = fileURLToPath(new URL("../site/install.sh", import.meta.url));
const mac = process.platform === "darwin";
const VERSION = "9.9.9";
// Tauri's names for the Linux AppImage architectures.
const APPIMAGE_ARCH = process.arch === "arm64" ? "aarch64" : "amd64";
// Prints its arguments, like the app does when the `duolo` command runs it with `__cli`.
const FAKE_APP = "#!/bin/sh\nprintf '%s|' \"$@\"\n";

let root: string;
let home: string;
let release: string;

const sha256 = (file: string) => createHash("sha256").update(readFileSync(file)).digest("hex");

function write(path: string, text: string) {
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, text);
}

/** Puts a release file in place, with its .sha256 unless `checksum` is false. */
function publish(name: string, build: (path: string) => void, checksum = true) {
  const path = join(release, "download", `v${VERSION}`, name);
  mkdirSync(join(path, ".."), { recursive: true });
  build(path);
  if (checksum) writeFileSync(`${path}.sha256`, `${sha256(path)}  ${name}\n`);
  return path;
}

function publishApp(checksum = true) {
  if (mac) {
    return publish("Duolo.app.tar.gz", (path) => {
      const stage = join(root, "stage");
      write(join(stage, "Duolo.app/Contents/MacOS/Duolo"), FAKE_APP);
      chmodSync(join(stage, "Duolo.app/Contents/MacOS/Duolo"), 0o755);
      write(
        join(stage, "Duolo.app/Contents/Info.plist"),
        `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleShortVersionString</key><string>${VERSION}</string></dict></plist>
`,
      );
      expect(spawnSync("tar", ["-czf", path, "-C", stage, "Duolo.app"]).status).toBe(0);
    }, checksum);
  }
  return publish(`Duolo_${VERSION}_${APPIMAGE_ARCH}.AppImage`, (path) => writeFileSync(path, FAKE_APP), checksum);
}

function run(...args: string[]) {
  const result = spawnSync("sh", [script, ...args], {
    env: {
      HOME: home,
      PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
      SHELL: "/bin/zsh",
      LANG: "en_US.UTF-8",
      DUOLO_PUBLIC_URL: "https://installer.example.org:9443/",
      DUOLO_DOWNLOAD_BASE: pathToFileURL(release).href,
      DUOLO_API_BASE: pathToFileURL(join(root, "api")).href,
    },
    encoding: "utf8",
  });
  return { status: result.status, out: result.stderr + result.stdout };
}

const appDir = () => join(home, "Apps");
const installedApp = () => (mac ? join(appDir(), "Duolo.app") : join(appDir(), "Duolo.AppImage"));
const shim = () => join(home, ".duolo/bin/duolo");

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "duolo-install-"));
  home = join(root, "home");
  release = join(root, "release");
  // English messages whatever the system language is.
  write(join(home, ".duolo/settings.json"), '{"language": "en"}\n');
  write(join(release, "latest/download/latest.json"), `{"version": "${VERSION}", "platforms": {}}\n`);
});

afterEach(() => rmSync(root, { recursive: true, force: true }));

describe.skipIf(!["darwin", "linux"].includes(process.platform) || (!mac && !["x64", "arm64"].includes(process.arch)))("install.sh", () => {
  it("installs the latest version and a duolo command that runs the app", () => {
    publishApp();
    const first = run("--dir", appDir());
    expect(first.status, first.out).toBe(0);
    expect(first.out).toContain(`Installed Duolo ${VERSION}`);
    expect(existsSync(installedApp())).toBe(true);

    const cli = spawnSync(shim(), ["new", "a b"], { encoding: "utf8" });
    expect(cli.stdout).toBe("__cli|new|a b|");
    // On PATH from the next shell on, and only once however often it runs.
    expect(readFileSync(join(home, ".zshrc"), "utf8")).toContain('export PATH="$HOME/.duolo/bin:$PATH" # duolo-install');

    const again = run("--dir", appDir());
    expect(again.status, again.out).toBe(0);
    if (mac) expect(again.out).toContain(`Duolo ${VERSION} is already installed`);
    expect(readFileSync(join(home, ".zshrc"), "utf8").match(/duolo-install/g)).toHaveLength(1);
  });

  it("writes the same duolo command as the app", () => {
    publishApp();
    expect(run("--dir", appDir(), "--no-modify-path").status).toBe(0);
    const exe = mac ? join(installedApp(), "Contents/MacOS/Duolo") : installedApp();
    // crates/duolo-app/src/platform.rs: install_cli
    expect(readFileSync(shim(), "utf8")).toBe(`#!/bin/sh\n# Duolo 的命令行，由桌面应用生成。\nexec '${exe}' __cli "$@"\n`);
    expect(existsSync(join(home, ".zshrc"))).toBe(false);
  });

  it("falls back to the checksum GitHub records", () => {
    const file = publishApp(false);
    const name = file.split("/").pop();
    write(
      join(root, "api/tags", `v${VERSION}`),
      JSON.stringify({ assets: [{ name: "other", digest: `sha256:${"0".repeat(64)}` }, { name, digest: `sha256:${sha256(file)}` }] }, null, 2),
    );
    const result = run("--dir", appDir());
    expect(result.status, result.out).toBe(0);
  });

  it("refuses a download that doesn't match its checksum", () => {
    const file = publishApp();
    writeFileSync(`${file}.sha256`, `${"0".repeat(64)}  x\n`);
    const result = run("--dir", appDir());
    expect(result.status).toBe(1);
    expect(result.out).toContain("did not download correctly");
    expect(existsSync(installedApp())).toBe(false);
  });

  it("explains a version that doesn't exist", () => {
    const result = run("--version", "0.0.1", "--dir", appDir());
    expect(result.status).toBe(1);
    expect(result.out).toContain("Duolo 0.0.1 was not found");
  });

  it("uninstalls and keeps the user's data", () => {
    publishApp();
    expect(run("--dir", appDir()).status).toBe(0);
    const result = run("--uninstall", "--dir", appDir());
    expect(result.status, result.out).toBe(0);
    expect(result.out).toContain("Duolo was removed");
    expect(existsSync(installedApp())).toBe(false);
    expect(existsSync(shim())).toBe(false);
    expect(readFileSync(join(home, ".zshrc"), "utf8")).not.toContain("duolo");
    expect(existsSync(join(home, ".duolo/settings.json"))).toBe(true);
  });

  it.skipIf(mac || process.arch !== "arm64")("says when a release has no ARM build", () => {
    // A release with only the x86_64 AppImage, like those before 0.2.16.
    publish(`Duolo_${VERSION}_amd64.AppImage`, (path) => writeFileSync(path, FAKE_APP));
    write(join(release, "download", `v${VERSION}`, "latest.json"), `{"version": "${VERSION}"}\n`);
    const result = run("--dir", appDir());
    expect(result.status).toBe(1);
    expect(result.out).toContain("There is no Duolo build for Linux");
  });

  it("installs only the duolo command on Linux servers", () => {
    if (mac) {
      const result = run("--cli-only");
      expect(result.status).toBe(1);
      expect(result.out).toContain("The standalone duolo command is for Linux");
      return;
    }
    const arch = process.arch === "arm64" ? "aarch64" : "x86_64";
    write(join(release, "download", `v${VERSION}`, "latest.json"), `{"version": "${VERSION}"}\n`);
    const missing = run("--cli-only");
    expect(missing.status).toBe(1);
    expect(missing.out).toContain(`Duolo ${VERSION} has no standalone duolo command`);

    publish(`duolo-${VERSION}-linux-${arch}.tar.gz`, (path) => {
      write(join(root, "cli/duolo"), FAKE_APP);
      chmodSync(join(root, "cli/duolo"), 0o755);
      expect(spawnSync("tar", ["-czf", path, "-C", join(root, "cli"), "duolo"]).status).toBe(0);
    });
    const result = run("--cli-only");
    expect(result.status, result.out).toBe(0);
    expect(readFileSync(shim(), "utf8")).toBe(FAKE_APP);
    expect(spawnSync(shim(), ["ls"], { encoding: "utf8" }).stdout).toBe("ls|");
    expect(readFileSync(join(home, ".zshrc"), "utf8")).toContain("duolo-install");
  });

  it("speaks the language picked in Duolo and rejects unknown options", () => {
    write(join(home, ".duolo/settings.json"), '{"language": "ja"}\n');
    const help = run("--help");
    expect(help.status).toBe(0);
    expect(help.out).toContain("Duolo をインストールします");
    expect(help.out).toContain("https://installer.example.org:9443/install.sh");
    const bad = run("--frobnicate");
    expect(bad.status).toBe(1);
    expect(bad.out).toContain("--frobnicate");
  });
});
