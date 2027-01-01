#!/usr/bin/env python3
"""Build a FreeBSD .pkg from a staged directory.

The pkg format is a zstd-compressed tar holding +COMPACT_MANIFEST,
+MANIFEST and the payload files under their install paths. The
manifest lists every file with its sha256, which is what
`pkg add` verifies. Usage:

    make-freebsd-pkg.py STAGE VERSION OUTPUT.pkg

STAGE holds omni-fetch plus man/, completions/, examples/ and
LICENSE, as tools/stage-extras.sh leaves them.
"""

import hashlib
import io
import json
import os
import subprocess
import sys
import tarfile

PREFIX = "/usr/local"

# staged path -> install path
LAYOUT = [
    ("omni-fetch", f"{PREFIX}/bin/omni-fetch", 0o755),
    ("man/omni-fetch.1", f"{PREFIX}/man/man1/omni-fetch.1", 0o644),
    ("completions/omni-fetch.bash",
     f"{PREFIX}/share/bash-completion/completions/omni-fetch", 0o644),
    ("completions/_omni-fetch",
     f"{PREFIX}/share/zsh/site-functions/_omni-fetch", 0o644),
    ("completions/omni-fetch.fish",
     f"{PREFIX}/share/fish/vendor_completions.d/omni-fetch.fish", 0o644),
    ("LICENSE", f"{PREFIX}/share/doc/omni-fetch/LICENSE", 0o644),
]


def collect(stage):
    files = []
    for src, dst, mode in LAYOUT:
        files.append((os.path.join(stage, src), dst, mode))
    examples = os.path.join(stage, "examples")
    for name in sorted(os.listdir(examples)):
        files.append((os.path.join(examples, name),
                      f"{PREFIX}/share/doc/omni-fetch/examples/{name}",
                      0o644))
    return files


def main():
    stage, version, output = sys.argv[1], sys.argv[2], sys.argv[3]
    files = collect(stage)
    payload = {}
    flatsize = 0
    for src, dst, _mode in files:
        with open(src, "rb") as fh:
            data = fh.read()
        payload[dst] = data
        flatsize += len(data)

    compact = {
        "name": "omni-fetch",
        "origin": "sysutils/omni-fetch",
        "version": version,
        "comment": "System information in the terminal",
        "maintainer": "Zukioralian",
        "www": "https://github.com/Zukioralian/omni-fetch",
        "abi": "FreeBSD:15:amd64",
        "arch": "freebsd:15:x86:64",
        "prefix": PREFIX,
        "flatsize": flatsize,
        "licenselogic": "single",
        "licenses": ["MIT"],
    }
    manifest = dict(compact)
    manifest["desc"] = "System information in the terminal, fast."
    manifest["files"] = {
        dst: hashlib.sha256(data).hexdigest()
        for dst, data in payload.items()
    }
    manifest["dirs"] = {}

    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w") as tar:
        for name, obj in (("+COMPACT_MANIFEST", compact),
                          ("+MANIFEST", manifest)):
            data = json.dumps(obj, sort_keys=True).encode()
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mode = 0o644
            tar.addfile(info, io.BytesIO(data))
        modes = {dst: mode for _src, dst, mode in files}
        for dst in sorted(payload):
            data = payload[dst]
            info = tarfile.TarInfo(dst.lstrip("/"))
            info.size = len(data)
            info.mode = modes[dst]
            tar.addfile(info, io.BytesIO(data))

    with open(output, "wb") as fh:
        subprocess.run(["zstd", "-q", "-19", "-c"], input=raw.getvalue(),
                       stdout=fh, check=True)
    print(f"{output}: {len(files)} files, flatsize {flatsize}")


if __name__ == "__main__":
    main()
