"""Look up known vulnerabilities in the bundled browser libraries and the model servers.

Reads only public advisory databases. `cargo audit` covers the Rust packages.
"""
import json
import os
import re
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def version(path, pattern):
    match = re.search(pattern, (ROOT / path).read_text(encoding="utf-8"))
    if not match:
        sys.exit(f"No version found in {path}. Update the pattern in {Path(__file__).name}.")
    return match[1]


def fetch(url, body=None, headers=None):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(url, data, {"Content-Type": "application/json", **(headers or {})})
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.load(response)


def npm(packages):
    found = fetch("https://registry.npmjs.org/-/npm/v1/security/advisories/bulk", {k: [v] for k, v in packages.items()})
    return {name: [f"{a['severity']}: {a['title']} {a['url']}" for a in found.get(name, [])] for name in packages}


def pypi(name, release):
    found = fetch(f"https://pypi.org/pypi/{name}/{release}/json")["vulnerabilities"]
    return [f"{v['id']}: {v.get('summary') or v['details'][:120]}" for v in found if not v.get("withdrawn")]


def github(ecosystem, package, release):
    token = os.environ.get("GH_TOKEN")
    found = fetch(f"https://api.github.com/advisories?ecosystem={ecosystem}&affects={package}@{release}",
                  headers={"Authorization": f"Bearer {token}"} if token else None)
    return [f"{a['severity']}: {a['summary']} {a['html_url']}" for a in found]


def main():
    libraries = {
        "dompurify": version("static/vendor/purify.min.js", r"DOMPurify (\d[\d.]+)"),
        "marked": version("static/vendor/marked.min.js", r"marked v(\d[\d.]+)"),
        "@highlightjs/cdn-assets": version("static/vendor/highlight.min.js", r"Highlight\.js v(\d[\d.]+)"),
    }
    # The core package gets the advisories. The bundled file comes from the CDN package.
    libraries["highlight.js"] = libraries["@highlightjs/cdn-assets"]
    vllm = version("src/vm-startup.sh", r"vllm-openai:v(\d[\d.]+)")
    ollama = version("src/cloud_run.rs", r"ollama[^\n]*?(\d+\.\d+\.\d+)")
    results = {(name, libraries[name]): found for name, found in npm(libraries).items()}
    results["vllm", vllm] = pypi("vllm", vllm)
    if "--no-github" not in sys.argv:
        results["ollama", ollama] = github("go", "github.com/ollama/ollama", ollama)
        caddy = version("docker-compose.yml", r"caddy:(\d+\.\d+\.\d+)")
        results["caddy", caddy] = github("go", "github.com/caddyserver/caddy/v2", caddy)
    for (name, release), found in results.items():
        print(f"{name} {release}: {'ok' if not found else ''}")
        for line in found:
            print("  " + line)
    if any(results.values()):
        sys.exit("Known vulnerabilities found.")


if __name__ == "__main__":
    main()
