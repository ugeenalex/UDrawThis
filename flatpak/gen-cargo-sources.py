#!/usr/bin/env python3
"""Генерирует cargo-sources.json для офлайн-сборки flatpak из Cargo.lock.

Поддерживаются крейты из crates.io и git-зависимости с закреплённым `rev`
(общий интерфейс uare-ui): они тоже кладутся в vendor, а `.cargo/config` подменяет их источник.
Использование: python3 gen-cargo-sources.py ../Cargo.lock cargo-sources.json
"""
import json
import sys
import tomllib

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
VENDOR = "cargo/vendor"


def main(lock_path: str, out_path: str) -> None:
    with open(lock_path, "rb") as f:
        lock = tomllib.load(f)

    sources = []
    git_sources = []
    for pkg in lock["package"]:
        source = pkg.get("source")
        if source is None:
            continue  # крейты workspace
        if source.startswith("git+"):
            # git+URL?rev=REV#COMMIT
            url_rev, commit = source[len("git+"):].split("#", 1)
            url, _, query = url_rev.partition("?")
            if not query.startswith("rev="):
                sys.exit(f"git-зависимость {pkg['name']} должна быть закреплена через rev")
            dest = f"{VENDOR}/{pkg['name']}-{pkg['version']}"
            sources.append({"type": "git", "url": url, "commit": commit, "dest": dest})
            sources.append({
                "type": "inline",
                "contents": json.dumps({"package": None, "files": {}}),
                "dest": dest,
                "dest-filename": ".cargo-checksum.json",
            })
            git_sources.append((source.split("#", 1)[0], url, query[len("rev="):]))
            continue
        if source != REGISTRY:
            sys.exit(f"неподдерживаемый источник {source} у {pkg['name']}")
        name, version, checksum = pkg["name"], pkg["version"], pkg["checksum"]
        dest = f"{VENDOR}/{name}-{version}"
        sources.append({
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
            "sha256": checksum,
            "dest": dest,
        })
        sources.append({
            "type": "inline",
            "contents": json.dumps({"package": checksum, "files": {}}),
            "dest": dest,
            "dest-filename": ".cargo-checksum.json",
        })

    config = (
        '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n'
        '[source.crates-io]\nreplace-with = "vendored-sources"\n'
    )
    for key, url, rev in dict.fromkeys(git_sources):
        config += f'\n[source."{key}"]\ngit = "{url}"\nrev = "{rev}"\nreplace-with = "vendored-sources"\n'
    sources.append({
        "type": "inline",
        "contents": config,
        "dest": "cargo",
        "dest-filename": "config.toml",
    })

    with open(out_path, "w", encoding="utf-8") as f:
        json.dump(sources, f, indent=2)
        f.write("\n")


if __name__ == "__main__":
    main(*sys.argv[1:3])
