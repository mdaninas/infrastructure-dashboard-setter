# Local development

The following commands use a **source checkout**. Run them from the repository root. If you installed the VM package, you can skip this section.

## Run with Docker Compose

Use Docker Engine and Compose v2 or later. Copy [`.env.example`](../.env.example) to `.env` and set a strong `APP_PASSWORD`. Keep the default local address and cookie settings for development.

```bash
docker compose up -d --build
docker compose ps
```

Open [http://localhost](http://localhost). Caddy forwards requests to the dashboard on port 8080 inside Docker. Compose sets `TRUST_PROXY=true` so the dashboard can use the client IP forwarded by Caddy for login rate limiting.

## Run with Rust

Install Rust 1.95 or later, a C/C++ compiler, and CMake. Run `cargo run --locked --bin llm-dashboard`, then open [http://127.0.0.1:8080](http://127.0.0.1:8080). The standalone binary uses `./data` by default. Set `DATA_DIR` to change it. The server refuses to start on a network address when `APP_PASSWORD` is empty or shorter than 12 characters.

For a Windows release build, run `cargo build --release --locked --bin llm-dashboard` and launch `target/release/llm-dashboard.exe`. The Rust binary includes the web interface.

## Run the tests

```bash
cargo test --locked
cargo test --locked --manifest-path starter/Cargo.toml
cargo build --locked --bin llm-dashboard --example mock_llm
python tests/api_smoke.py
python tests/hub_smoke.py
python tests/install_smoke.py
python tests/init_smoke.py
python tests/cloudshell_smoke.py
node --test tests/infra.test.mjs
```

Use Python 3. The API tests start temporary dashboard and mock model processes. The installer tests use Bash and temporary directories. They also check the Compose configuration when the Docker CLI is available. On Windows, set `BASH_EXE` to the path of Git Bash. The browser test opens every page in both themes, checks accessibility, and tries the chat in two tabs. It needs Chrome (or a path in `CHROME_PATH`) and two packages outside the repository.

```bash
npm install --prefix ../browser-tools playwright-core@1.66.1 axe-core@4.14.1
BROWSER_TOOLS=../browser-tools node tests/browser_smoke.mjs
```

The Cloud Shell test requires the Cloud Shell release archive and checksum in `target/` and runs the extracted server on Linux x86_64.

## Check style

CI also runs these checks. They do not block a release.

```bash
cargo fmt --check && cargo fmt --check --manifest-path starter/Cargo.toml
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --all-targets --manifest-path starter/Cargo.toml -- -D warnings
git ls-files '*.sh' | xargs shellcheck -x -S warning
```

## Check dependencies

A [weekly workflow](../.github/workflows/dependencies.yml) looks for known vulnerabilities in the Rust packages, the browser libraries in `static/vendor`, vLLM, Ollama and Caddy. A failed run means that something needs an update. Run it locally with `python tests/dependency_check.py` and `cargo audit`.

## How releases work

Each push to `main` runs the [package workflow](../.github/workflows/package.yml). A separate job first runs the Rust, API, Hub receiver and browser tests, and nothing is published if one fails. GitHub Actions then builds the Linux amd64 image, bundles it with Caddy, installs the archive on a clean runner, and checks `/api/health`. It also packs the server alone for Cloud Shell. After the tests pass, it publishes two formats.

- [GitHub Releases](https://github.com/mdaninas/infrastructure-dashboard-setter/releases) provides the installers, the VM archive, the Cloud Shell archive, and their SHA-256 checksums.
- [GitHub Packages](https://github.com/mdaninas/infrastructure-dashboard-setter/pkgs/container/infrastructure-dashboard-setter) provides the dashboard image at `ghcr.io/mdaninas/infrastructure-dashboard-setter:latest`. Use the `sha-<full-commit-sha>` tag to pin a build. Access depends on [registry visibility](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry).
