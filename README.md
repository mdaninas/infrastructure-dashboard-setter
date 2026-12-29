# <img src="static/img/brand.svg" width="40" height="40" align="absmiddle" alt=""> LMV

[![Package dashboard](https://github.com/mdaninas/infrastructure-dashboard-setter/actions/workflows/package.yml/badge.svg)](https://github.com/mdaninas/infrastructure-dashboard-setter/actions/workflows/package.yml)
[![Latest release](https://img.shields.io/github/v/release/mdaninas/infrastructure-dashboard-setter)](https://github.com/mdaninas/infrastructure-dashboard-setter/releases/latest)
[![MIT license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Create VMs, deploy language models on Google Cloud, and chat with them from your browser. The dashboard runs in Google Cloud Shell or on a small CPU-only VM and saves conversations in SQLite.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/daftar-vm-dark.webp">
  <img src="docs/images/daftar-vm-light.webp" alt="Daftar VM page with the number of active VMs, a color-coded strip with one block per VM, and the VM inventory with a type column">
</picture>

*The **Daftar VM** page with sample data. The interface is in Indonesian and has light and dark themes.*

## What you can do

| Page | Use it to |
| --- | --- |
| **Daftar VM** | [List every VM in the project](docs/dashboard.md#view-existing-vms) and [monitor](docs/dashboard.md#monitor-a-vm) its CPU, memory, disk and GPU |
| **Native VM** | [Create a VM without a model](docs/dashboard.md#create-a-vm-without-a-model) and copy its SSH command |
| **LLM VM** | [Estimate model requirements](docs/compute-engine-models.md#estimate-model-requirements), then deploy to [Compute Engine](docs/compute-engine-models.md#deploy-a-model-to-compute-engine) or [Cloud Run](docs/cloud-run.md) |
| **Provider** | [Connect Hugging Face](#try-hugging-face) or another OpenAI-compatible server |

## How it is built

One Rust binary serves the interface and the API. It keeps its data in SQLite and reaches private model VMs through IAP tunnels. See the [architecture](docs/architecture.md) for a diagram, the source layout and the design decisions.

| Part | Technology |
| --- | --- |
| Backend | Rust, axum, Tokio, SQLite |
| Interface | HTML, CSS and JavaScript modules without a build step |
| Models | vLLM, Ollama, llama.cpp, Transformers, or any OpenAI-compatible API |
| Google Cloud | Compute Engine, Cloud Run, IAP, Cloud Monitoring |
| Delivery | Docker Compose, Caddy, GitHub Actions |

## Prerequisites

| To run it | You need |
| --- | --- |
| In Cloud Shell | A Google account, and a project with billing if you want to create VMs |
| On a VM | Ubuntu or Debian x86_64 with systemd, `sudo` and `curl` |
| From source | Rust 1.95 or later with a C/C++ compiler and CMake, or Docker with Compose v2 |

## Google Cloud quickstart

Run the dashboard inside your [Cloud Shell](https://console.cloud.google.com/cloudshell) session. Starting it creates no VMs or Cloud Run services.

1. At the `@cloudshell` prompt, install and start the [launcher](cloudshell.py).

   ```sh
   curl -fsSL https://github.com/mdaninas/infrastructure-dashboard-setter/releases/latest/download/cloudshell.py -o ~/cloudshell.py.new &&
   mv ~/cloudshell.py.new ~/cloudshell.py &&
   python3 ~/cloudshell.py --update
   ```

2. Choose a dashboard password of at least 12 characters and type it twice. The terminal hides your input.
3. If Cloud Shell asks you to authorize `gcloud`, click **Authorize**.
4. Keep the process running. Select **Web Preview → Preview on port 8080**, enter your password and click **Masuk** (Sign in).

| Next time | Command |
| --- | --- |
| Start again without downloading | `python3 ~/cloudshell.py` |
| Update to the latest release | `python3 ~/cloudshell.py --update` |

The dashboard goes offline when the Cloud Shell session ends, but your data stays in your home directory. Cloud Shell can delete a home directory that is not used for a long time, so [download a backup](docs/dashboard.md#back-up-and-restore-data) of anything you want to keep. See [passwords, ports and security](docs/cloud-shell.md).

> [!IMPORTANT]
> VMs and models you deploy are billed to your project and keep running after Cloud Shell closes. Anyone who can sign in to the dashboard can create billable resources with your account.

## Install on a VM

Use a VM when the dashboard should stay online. Run this **on the VM** as your regular SSH user.

```bash
setup=$(curl -fsSL https://github.com/mdaninas/infrastructure-dashboard-setter/releases/latest/download/install.sh) && bash -c "$setup"
```

The [VM guide](docs/host-on-vm.md) covers creating the VM, opening the dashboard over SSH or HTTPS, finding the password, updates and backups.

## Run from source

```bash
git clone https://github.com/mdaninas/infrastructure-dashboard-setter.git
cd infrastructure-dashboard-setter
cargo run --locked --bin llm-dashboard
```

Open [http://127.0.0.1:8080](http://127.0.0.1:8080). No password is needed while only your computer can reach it. Creating VMs works only in Cloud Shell, so elsewhere the VM pages show a preview with estimated costs. [`.env.example`](.env.example) lists all settings, and [Local development](docs/development.md) covers Docker Compose and the tests.

## Try Hugging Face

The quickest way to a first chat, with no model to deploy.

1. Create a [Hugging Face token](https://huggingface.co/settings/tokens) with **Make calls to Inference Providers** enabled.
2. Open **Provider** and click **Tambah provider** (Add provider).
3. Enter a name, the base URL `https://router.huggingface.co/v1`, and the token as the API key. Click **Simpan provider** (Save provider).
4. Click **Buka Chat** on the new card, use **Cari model** (Search models) to pick a model, and send a prompt. You can also enter a model ID such as `openai/gpt-oss-20b:groq` if your provider supports it.

You can also set `HF_TOKEN` or `OPENAI_API_KEY` in `.env` and rerun the installer. For another OpenAI-compatible provider, enter its base URL ending in `/v1` and a model ID it serves.

## Documentation

| Guide | Contents |
| --- | --- |
| [Cloud Shell](docs/cloud-shell.md) | Updates, ports, passwords and security |
| [Use the dashboard](docs/dashboard.md) | Pages, VM list, monitoring, backups and plain VMs |
| [Models on Compute Engine](docs/compute-engine-models.md) | Sizing, deployment, GPU quota, gated models and costs |
| [Models on Cloud Run](docs/cloud-run.md) | Google Cloud connection, permissions and deployment |
| [Host on a VM](docs/host-on-vm.md) | VM creation, installation, HTTPS, updates and backups |
| [Troubleshooting](docs/troubleshooting.md) | Common problems and logs |
| [Architecture](docs/architecture.md) | Diagram, source layout and design decisions |
| [Local development](docs/development.md) | Docker Compose, Rust, tests and releases |
| [Infrastructure tools](docs/infrastructure-tools.md) | Static IP, vLLM on a GPU, and remote VM start and stop |

## License

[MIT](LICENSE). The bundled font and JavaScript libraries keep their own licenses, stored next to them in `static/`.
