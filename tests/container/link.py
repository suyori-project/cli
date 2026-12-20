"""Link a disposable tracker using the real Public API before testing sync."""

import json
import ssl
import sys
from pathlib import Path
from urllib.request import Request, urlopen

FILES = Path("/run/edge")


def rpc(method, body):
    request = Request(
        "https://edge:8443/suyori.api.v1.ProfileService/" + method,
        json.dumps(body).encode(),
        {
            "Content-Type": "application/json",
            "Connect-Protocol-Version": "1",
            "Authorization": "Bearer " + (FILES / "owner").read_text(),
        },
    )
    with urlopen(
        request, context=ssl.create_default_context(cafile=FILES / "ca.crt"), timeout=12
    ) as response:
        return json.load(response)


body = {"profileId": sys.argv[1], "pluginId": "library_anilist", "redirectUri": "https://edge:8443/callback"}
first = rpc("StartProfileTrackerOAuth", body)
result = rpc(
    "CompleteProfileTrackerOAuth", {**body, "state": first["state"], "code": (FILES / "code").read_text()}
)
if result["link"]["pluginId"] != body["pluginId"]:
    raise SystemExit(1)
