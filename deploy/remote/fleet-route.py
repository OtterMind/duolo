"""Apply Duolo's host-specific route to an existing APISIX gateway.

Run on the gateway, passing the healthy backend IPs in priority order. During a
rollout omit the node being upgraded, then add it back after its health check.
"""

import argparse
import ipaddress
import json
import time
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.request import ProxyHandler, Request, build_opener

import yaml


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--template", required=True, type=Path)
    parser.add_argument("--domain", required=True)
    parser.add_argument("--proxy-network", required=True, type=ipaddress.IPv4Network)
    parser.add_argument("nodes", nargs="+", type=ipaddress.IPv4Address)
    args = parser.parse_args()
    if len(set(args.nodes)) != len(args.nodes):
        parser.error("each backend must occur once")

    local_http = build_opener(ProxyHandler({}))
    settings = yaml.safe_load(args.config.read_text())
    keys = settings["deployment"]["admin"]["admin_key"]
    key = next(item["key"] for item in keys if item["role"] == "admin")
    template = args.template.read_text().replace("__NODES__", "      []").replace("__HOST__", args.domain)
    config = yaml.safe_load(template)
    upstream, = config["upstreams"]
    route, = config["routes"]
    route["remote_addrs"] = [str(args.proxy_network)]
    route["plugins"] = {"response-rewrite": {
        "vars": [["uri", "==", "/health"], ["http_x_duolo_release_probe", "==", "1"]],
        "headers": {"set": {"X-Duolo-Upstream": "$upstream_addr"}},
    }}
    for priority, address in enumerate(reversed(args.nodes)):
        with local_http.open(f"http://{address}:8787/health", timeout=5) as response:
            if json.load(response).get("ok") is not True:
                raise SystemExit(f"Unhealthy backend: {address}")
        upstream["nodes"].append({"host": str(address), "port": 8787, "weight": 1, "priority": priority})

    labels = {"managed-by": "duolo-fleet"}
    updates = []
    for kind, resource in (("upstreams", upstream), ("routes", route)):
        url = f"http://127.0.0.1:9180/apisix/admin/{kind}/{resource['id']}"
        headers = {"X-API-KEY": key, "Content-Type": "application/json"}
        try:
            with local_http.open(Request(url, headers=headers), timeout=5) as response:
                existing = json.load(response)["value"]
                if existing.get("labels", {}).get("managed-by") != labels["managed-by"]:
                    raise SystemExit(f"Existing {kind}/{resource['id']} belongs to another deployment")
        except HTTPError as error:
            if error.code != 404:
                raise
        resource["labels"] = labels
        updates.append(Request(url, headers=headers, method="PUT", data=json.dumps(resource).encode()))
    for request in updates:
        with local_http.open(request, timeout=10) as response:
            print(request.full_url.rsplit("/admin/", 1)[1], response.status)

    # The Admin API acknowledges etcd writes before the proxy workers have picked them up.
    primary = f"{args.nodes[0]}:8787"
    probe = Request("http://127.0.0.1:9080/health", headers={"Host": args.domain, "X-Duolo-Release-Probe": "1"})
    successes = 0
    for _ in range(40):
        try:
            with local_http.open(probe, timeout=3) as response:
                if response.headers.get("X-Duolo-Upstream") == primary and json.load(response).get("ok") is True:
                    successes += 1
                    if successes == 3:
                        print(f"Gateway serving {primary}")
                        return
                else:
                    successes = 0
        except (URLError, TimeoutError):
            successes = 0
        time.sleep(0.5)
    raise SystemExit(f"Gateway did not switch to {primary}")


if __name__ == "__main__":
    main()
