# Architecture

One Rust binary serves the web interface and the API, stores its data in SQLite, and calls Google Cloud and the model servers. The browser never talks to a model or to Google Cloud directly. The one exception is the size estimator, which reads public model files from Hugging Face.

```mermaid
flowchart LR
  B[Browser] -->|HTTPS or Web Preview| D[Dashboard<br>Rust and axum]
  D --> S[(SQLite)]
  D -->|IAP tunnel| V[LLM VM<br>vLLM, Ollama, llama.cpp]
  D -->|ID token| R[Cloud Run<br>Ollama]
  D -->|API key| P[Hosted providers<br>Hugging Face, OpenAI]
  D -->|REST and gcloud| G[Google Cloud APIs]
  T[Starter on Cloud Run] -->|start and stop| H[Dashboard VM]
```

## Where to find things

| Path | Contents |
| --- | --- |
| `src/main.rs`, `src/config.rs` | Startup, security headers and environment variables |
| `src/auth.rs` | Password, sessions, login limits and origin checks |
| `src/api.rs`, `src/api/` | HTTP routes for chat, history, providers and backups |
| `src/answers.rs` | Answers in progress, which finish even when the browser closes |
| `src/providers.rs` | Model servers, encrypted API keys and streaming |
| `src/compute.rs`, `src/compute/` | VMs with a model, plain VMs and monitoring |
| `src/vm_plan.rs`, `src/vm_check.rs` | Machine choice, prices and GPU quota |
| `src/vm-*.sh` | Scripts that run inside a new VM |
| `src/cloud_*.rs` | Cloud Run deployments and Google sign-in |
| `src/gcp.rs` | Power control of the VM that hosts the dashboard |
| `static/` | Interface in plain HTML, CSS and JavaScript modules, embedded in the binary |
| `starter/` | Separate web app that starts and stops the dashboard VM |
| `deploy/`, `install.sh`, `init.sh`, `cloudshell.py` | Packaging and installation |
| `tests/`, `examples/mock_llm.rs` | Integration tests and a mock model server |

## Design decisions

- **One protocol for models.** Every model server is reached through the OpenAI-compatible API (`/v1/chat/completions` and `/v1/models`), so a new provider needs only a base URL and a key.
- **No frontend build step.** The interface uses browser modules and a few libraries stored in `static/vendor/`. The Content Security Policy blocks inline scripts and remote images, so a model answer cannot run code or send chat text elsewhere.
- **Keys stay on the server.** API keys are encrypted in SQLite. The browser only learns whether a key exists and sees a short hint. The encryption key is `SECRET_KEY` or the file `.secret_key` in the data folder. The dashboard refuses to start when that file cannot be read, because a new key would make the stored ones unreadable.
- **The server owns an answer.** It stores the question first, then streams the answer. Closing the tab does not stop it, and other tabs can follow along.
- **Private model VMs.** A firewall rule lets only Google IAP reach the model port. The dashboard connects through an IAP tunnel, one per VM.
- **Answer metrics are measured on the server.** Time to first token, latency, token counts and speed are saved with each message. Token counts are estimated from the stream when the provider does not report them.
- **Deployments survive a restart.** Their state is in SQLite and background workers continue from there.
