#!/usr/bin/env python3
"""安装当前用户的 macOS 签名监听服务，保留其它项目配置。"""
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys

root = Path.home() / "Library/Application Support/Duolo Windows Signer"
source = Path(__file__).resolve().parent
label = "io.duolo.windows-signing"
domain = f"gui/{os.getuid()}"
os.umask(0o077)
(root / "products").mkdir(parents=True, exist_ok=True)
if not os.access(root / "hardware/sign", os.X_OK):
    sys.exit(f"Configure the local hardware signing executable first: {root}/hardware/sign")
bins = [shutil.which(tool) for tool in ("gh", "java", "osslsigncode")]
if not all(bins):
    sys.exit("Install gh, java and osslsigncode before installing the listener.")
for src, dest in [("worker.py", root / "worker.py"), ("duolo.json", root / "products/duolo.json")]:
    tmp = dest.with_suffix(".installing")
    shutil.copyfile(source / src, tmp)
    tmp.replace(dest)
agents = Path.home() / "Library/LaunchAgents"
agents.mkdir(exist_ok=True)
plist = agents / (label + ".plist")
path = ":".join(dict.fromkeys([str(Path(p).parent) for p in bins] + ["/usr/bin", "/bin"]))
with plist.open("wb") as stream:
    plistlib.dump({
        "Label": label, "ProgramArguments": [sys.executable, str(root / "worker.py")],
        "RunAtLoad": True, "StartInterval": 60,
        "EnvironmentVariables": {"PATH": path, "PYTHONUNBUFFERED": "1"},
        "StandardOutPath": str(root / "listener.log"), "StandardErrorPath": str(root / "listener.log")
    }, stream)
subprocess.run(["launchctl", "bootout", domain + "/" + label], capture_output=True)
subprocess.run(["launchctl", "bootstrap", domain, plist], check=True)
