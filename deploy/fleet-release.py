"""Roll a staged Linux release across Duolo backends behind an existing APISIX."""

import argparse
import ipaddress
import re
import shlex
import subprocess
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gateway", required=True, help="SSH destination for the APISIX host")
    parser.add_argument("--identity", type=Path)
    parser.add_argument("--domain", required=True)
    parser.add_argument("--proxy-network", required=True, type=ipaddress.IPv4Network)
    parser.add_argument("--apisix-config", required=True)
    parser.add_argument("release")
    parser.add_argument("nodes", nargs="+", help="SSH destination=backend IPv4, primary first")
    args = parser.parse_args()
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]*", args.release):
        parser.error("invalid release name")
    nodes = []
    for value in args.nodes:
        target, sep, address = value.partition("=")
        if not sep or not target or target.startswith("-"):
            parser.error("expected SSH destination=backend IPv4")
        nodes.append((target, str(ipaddress.IPv4Address(address))))
    if len(set(n[1] for n in nodes)) != len(nodes) or len(nodes) < 2:
        parser.error("at least two distinct backend addresses are required")

    ssh = ["ssh", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes", "-o", "ConnectTimeout=10"]
    if args.identity:
        ssh.extend(["-o", "IdentitiesOnly=yes", "-i", str(args.identity)])

    def run(host, *command):
        subprocess.run([*ssh, "--", host, shlex.join(command)], check=True, stdin=subprocess.DEVNULL)

    gateway_dir = "/opt/duolo/gateway/deploy"

    def route(members):
        run(args.gateway, "python3", f"{gateway_dir}/remote/fleet-route.py",
            "--config", args.apisix_config, "--template", f"{gateway_dir}/apisix/apisix.yaml.tmpl",
            "--domain", args.domain, "--proxy-network", str(args.proxy_network), *(ip for _, ip in members))

    lock = "flock -n /opt/duolo/shared/fleet-release.lock sh -c 'echo ready; cat >/dev/null'"
    with subprocess.Popen([*ssh, "--", args.gateway, lock], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True) as guard:
        try:
            if guard.stdout.readline().strip() != "ready":
                raise SystemExit("Could not acquire the gateway release lock")
            for host, _ in nodes:
                run(host, "test", "-x", f"/opt/duolo/releases/{args.release}/node")
                run(host, "test", "-r", f"/opt/duolo/releases/{args.release}/app/dist/main.js")
            for node in reversed(nodes):
                if guard.poll() is not None:
                    raise SystemExit("Lost the gateway release lock")
                print(f"Draining {node[1]}", flush=True)
                route([n for n in nodes if n != node])
                run(node[0], "bash", "/opt/duolo/activate-node.sh", args.release)
                route(nodes)
        finally:
            guard.stdin.close()


if __name__ == "__main__":
    main()
