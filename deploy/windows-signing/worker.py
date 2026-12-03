#!/usr/bin/env python3
"""从受信任的 GitHub 发布工作流领取 Windows 安装包。"""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time
from zipfile import ZipFile

HOME = Path.home() / "Library/Application Support/Duolo Windows Signer"
TAG = re.compile(r"v\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?", re.ASCII)


def gh(*args, output=subprocess.PIPE):
    result = subprocess.run(["gh", *args], check=True, stdout=output, timeout=600)
    return result.stdout.decode().strip() if result.stdout else ""


def api(repo, path):
    return json.loads(gh("api", f"repos/{repo}/{path}"))


def draft(repo, tag):
    data = json.loads(gh("release", "view", tag, "-R", repo, "--json", "isDraft,assets,databaseId"))
    if not data["isDraft"]:
        raise ValueError(f"{tag} is already published")
    return data


def digest(path):
    with path.open("rb") as f:
        h = hashlib.sha256()
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
        return "sha256:" + h.hexdigest()


def extract(archive, paths, directory):
    # 只解出本机白名单指定的安装包，文件名不由下载内容决定。
    with ZipFile(archive) as z:
        entries = [entry.filename for entry in z.infolist() if not entry.is_dir()]
        if sorted(entries) != sorted(paths):
            raise ValueError("Unexpected installer set")
        for name in paths:
            dest = directory / Path(name).name
            if dest.suffix.lower() not in (".exe", ".msi") or z.getinfo(name).file_size > 2**31:
                raise ValueError("Invalid installer")
            with z.open(name) as src, dest.open("xb") as out:
                shutil.copyfileobj(src, out)


def sign(path, product):
    # 驱动脚本的输出可能含有本机凭据，不转发原始日志。
    result = subprocess.run([HOME / "hardware/sign", path], stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=240)
    if result.returncode:
        if re.search(rb"CKR_PIN_(INCORRECT|LOCKED|FINAL_TRY)", result.stderr + result.stdout):
            (HOME / "pin-blocked").touch()
            raise ValueError("Token PIN rejected. Check token before removing pin-blocked.")
        raise ValueError(f"Jsign failed for {path.name}. Check USB key and timestamp service.")
    stamped = path.with_name(path.name + ".timestamped")
    subprocess.run(["osslsigncode", "add", "-h", "sha256", "-ts", "http://timestamp.digicert.com",
                    "-ts", "http://timestamp.sectigo.com", "-in", path, "-out", stamped],
                   check=True, stdout=subprocess.DEVNULL, timeout=120)
    stamped.replace(path)
    args = ["osslsigncode", "verify", "-require-leaf-hash", "sha256:" + product["certificate_sha256"]]
    ca = HOME / "hardware/ca-bundle.pem"
    if ca.exists():
        args += ["-CAfile", str(ca), "-TSA-CAfile", str(ca)]
    # 本机 OpenSSL 的 HTTP 客户端有时截断较大的 CRL，交给 curl 完整下载。
    if crl_url := product.get("crl_url"):
        der = path.parent / "revocations.der"
        pem = path.parent / "revocations.pem"
        subprocess.run(["curl", "-fsSL", "--max-time", "40", "-o", der, crl_url], check=True)
        subprocess.run(["openssl", "crl", "-inform", "DER", "-in", der, "-out", pem], check=True)
        args += ["-CRLfile", str(pem)]
    verified = subprocess.run([*args, "-in", path], capture_output=True, timeout=120)
    if verified.returncode or b"Timestamp Server Signature verification: ok" not in verified.stdout:
        raise ValueError(f"Publisher, timestamp or trust verification failed for {path.name}")


def source(product, tag):
    repo, workflow = product["repository"], product["workflow"]
    pages = json.loads(gh("api", "--paginate", "--slurp",
                          f"repos/{repo}/actions/workflows/{workflow}/runs?branch={tag}&per_page=100"))
    for run in (run for page in pages for run in page["workflow_runs"]):
        if (run["event"] not in ("push", "workflow_dispatch") or run["head_branch"] != tag
                or run["head_repository"]["full_name"] != repo
                or run["path"] != ".github/workflows/" + workflow or run["conclusion"] == "cancelled"):
            continue
        artifacts = api(repo, f"actions/runs/{run['id']}/artifacts?per_page=100")["artifacts"]
        available = {a["name"]: a for a in artifacts if not a["expired"]}
        archive = available.get(product["artifact"])
        if archive:
            # 重跑期间旧产物可能还没有替换，等该轮结束后再选。
            if run.get("run_attempt", 1) > 1 and run["status"] != "completed":
                return
            break
        if run["status"] != "completed":
            return
    else:
        return
    # 只为已进入指定发布分支的提交签名，支持轻量标签和带注释标签。
    ref = api(repo, "git/ref/tags/" + tag)["object"]
    while ref["type"] == "tag":
        ref = api(repo, "git/tags/" + ref["sha"])["object"]
    if ref["type"] != "commit" or ref["sha"] != run["head_sha"]:
        raise ValueError("Tag and build commit differ")
    comparison = api(repo, f"compare/{ref['sha']}...{product['branch']}?per_page=1")
    if comparison["status"] not in ("ahead", "identical"):
        raise ValueError("Tag is outside the trusted release branch")
    ready = product.get("ready_artifact")
    if ready and ready not in available and run["status"] == "completed":
        raise ValueError(f"Missing {ready} in build {run['id']}; rerun the failed release job")
    return run["id"], archive, not ready or ready in available


def notify(message):
    print(message, flush=True)
    subprocess.run(["osascript", "-e", "on run argv", "-e",
                    'display notification (item 1 of argv) with title "Windows release signing"',
                    "-e", "end run", message], check=False, timeout=15)


def process(product, tag, state):
    repo = product["repository"]
    job = source(product, tag)
    if not job:
        return
    run_id, artifact, ready = job
    job_id = str(artifact["id"])
    done = state / (job_id + ".dispatched")
    if done.exists():
        return
    if (HOME / "pin-blocked").exists():
        raise ValueError("Token PIN is blocked")
    paths = [p.format(version=tag[1:], tag=tag) for p in product["files"]]
    names = [Path(p).name for p in paths]
    if not names or len(names) != len(set(names)):
        raise ValueError("Expected unique installer names")
    with tempfile.TemporaryDirectory(dir=state) as temp:
        directory = Path(temp)
        release = draft(repo, tag)
        assets = {a["name"]: a for a in release["assets"]}
        receipt = state / (job_id + ".json")
        hashes = json.loads(receipt.read_text()) if receipt.exists() else {}
        pending = [n for n in names if n not in hashes
                   or assets.get(n, {}).get("digest") != hashes[n] or assets[n].get("state") != "uploaded"]
        if pending:
            archive = directory / "build.zip"
            with archive.open("wb") as f:
                gh("api", f"repos/{repo}/actions/artifacts/{job_id}/zip", output=f)
            if digest(archive) != artifact["digest"]:
                raise ValueError("Source artifact SHA-256 mismatch")
            extract(archive, paths, directory)
            for name in pending:
                sign(directory / name, product)
            for name in pending:
                file = directory / name
                current = draft(repo, tag)
                if current["databaseId"] != release["databaseId"]:
                    raise ValueError("Draft release changed")
                gh("release", "upload", tag, str(file), "-R", repo, "--clobber")
                uploaded = next(a for a in draft(repo, tag)["assets"] if a["name"] == name)
                file_digest = digest(file)
                if uploaded["digest"] != file_digest:
                    raise ValueError("Uploaded asset differs from signed file")
                hashes[name] = file_digest
                tmp = receipt.with_suffix(".tmp")
                tmp.write_text(json.dumps(hashes))
                tmp.replace(receipt)
        if not ready:
            return
        draft(repo, tag)
        gh("workflow", "run", product["finalizer"], "-R", repo, "--ref", tag,
           "-f", f"run_id={run_id}", "-f", f"artifact_id={job_id}", "-f", "digests=" + json.dumps(hashes))
        done.touch()
        notify(f"{repo} {tag}: signed installers uploaded; GitHub verification requested.")


def poll():
    for config in sorted((HOME / "products").glob("*.json")):
        state = HOME / "state" / config.stem
        state.mkdir(parents=True, exist_ok=True)
        service_error = state / "listener.error"
        try:
            product = json.loads(config.read_text())
            repo = product["repository"]
            tags = gh("api", "--paginate", f"repos/{repo}/releases?per_page=100",
                      "--jq", ".[] | select(.draft) | .tag_name").splitlines()
            service_error.unlink(missing_ok=True)
            for tag in filter(TAG.fullmatch, tags):
                error = state / (tag + ".error")
                if error.exists() and time.time() - error.stat().st_mtime < 900:
                    continue
                try:
                    process(product, tag, state)
                    error.unlink(missing_ok=True)
                except Exception as e:
                    if not error.exists() or error.read_text() != str(e):
                        notify(f"{repo} {tag}: {e}")
                    error.write_text(str(e))
        except Exception as e:
            if not service_error.exists() or service_error.read_text() != str(e):
                notify(f"{config.name}: {e}")
                service_error.write_text(str(e))


if __name__ == "__main__":
    os.umask(0o077)
    with (HOME / "worker.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        poll()
