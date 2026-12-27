#!/usr/bin/env python3
"""Ask a running `opencode serve --service` to load one workspace location.

Usage: zubug-campaign-location.py <service-json> <workspace-directory>

The service writes its URL and password to <service-json> (the state dir's
opencode/service.json). The request is the same one made when a browser opens
the workspace; without it the workspace's plugins are never loaded.
"""
import base64
import json
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

TIMEOUT_SECONDS = 60


def read_service(path):
    try:
        with open(path, encoding="utf-8") as handle:
            data = json.load(handle)
    except (OSError, ValueError):
        return None
    if not isinstance(data, dict):
        return None
    url = data.get("url")
    password = data.get("password")
    if isinstance(url, str) and url and isinstance(password, str) and password:
        return url, password
    return None


def load(url, password, directory):
    query = urllib.parse.urlencode({"location[directory]": directory})
    token = base64.b64encode(f"opencode:{password}".encode("utf-8")).decode("ascii")
    request = urllib.request.Request(
        url.rstrip("/") + "/api/location?" + query,
        headers={"Authorization": f"Basic {token}"},
    )
    # Loopback service: never send the password through a proxy.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(request, timeout=15) as response:
        return response.status


def main(argv):
    if len(argv) != 3:
        print("usage: zubug-campaign-location.py <service-json> <workspace-directory>", file=sys.stderr)
        return 2
    service_file, directory = argv[1], argv[2]
    deadline = time.monotonic() + TIMEOUT_SECONDS
    last = f"service file not ready: {service_file}"
    while time.monotonic() < deadline:
        info = read_service(service_file)
        if info is not None:
            url, password = info
            try:
                status = load(url, password, directory)
                if status == 200:
                    print(f"loaded {directory} from {url}")
                    return 0
                last = f"location request answered {status}"
            except urllib.error.HTTPError as error:
                last = f"location request answered {error.code}"
            except (OSError, urllib.error.URLError) as error:
                last = f"location request failed: {error}"
        time.sleep(0.2)
    print(f"could not load {directory}: {last}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
