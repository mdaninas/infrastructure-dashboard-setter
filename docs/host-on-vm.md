# Host the dashboard on a VM

## Host on Compute Engine

Use [Cloud Shell](https://console.cloud.google.com/cloudshell) to create a Compute Engine VM and reach it through an SSH tunnel. The dashboard stays on the VM when you close the browser. You can leave inbound web ports 80 and 443 closed.

> [!IMPORTANT]
> This example creates a **billable VM** in Jakarta (`asia-southeast2-a`) with a 30 GB disk and an external IP. You need active billing, permission to enable the Compute Engine API and create a VM, and SSH access with `sudo`. The commands assume the default VPC allows SSH from Cloud Shell.

### Create the VM

**In Cloud Shell**, check the active project before creating resources.

```sh
gcloud config get-value project
```

If the ID is wrong, run `gcloud config set project YOUR_PROJECT_ID` with your project ID. If you already have a running VM named `llm-dashboard` in this zone, [connect to it](#connect-over-ssh).

```sh
gcloud services enable compute.googleapis.com &&
gcloud compute instances create llm-dashboard \
  --zone=asia-southeast2-a \
  --machine-type=e2-medium \
  --image-family=debian-12 \
  --image-project=debian-cloud \
  --boot-disk-size=30GB \
  --boot-disk-type=pd-balanced \
  --no-service-account \
  --no-scopes
```

Wait for `RUNNING`. This VM has no attached service account. For your first chat, you can [use a Hugging Face token](../README.md#try-hugging-face). To deploy models to Cloud Run later, [connect a Google account](cloud-run.md#connect-google-cloud) or attach a service account with the required permissions.

### Connect over SSH

**In Cloud Shell**, open an [SSH session](https://docs.cloud.google.com/sdk/gcloud/reference/compute/ssh) that forwards port 8080 in Cloud Shell to port 80 on the VM.

```sh
gcloud compute ssh llm-dashboard --zone=asia-southeast2-a \
  -- -o ExitOnForwardFailure=yes -L 127.0.0.1:8080:127.0.0.1:80
```

On the first connection, follow the prompts to create an SSH key. Once the prompt changes from `@cloudshell` to `@llm-dashboard`, you're on the VM. **Keep this session open** and run the installer below. If the dashboard is already installed, [open Web Preview](#cloud-shell-web-preview).

## Install on a VM

The installer supports **Ubuntu or Debian x86_64 (amd64)** with systemd, SSH, `sudo`, `curl`, and internet access. Run it as your regular SSH user. You don't need Git, Rust, or a registry login.

### 1. Download and install

**On the VM**, run this command for private access, including Cloud Shell Web Preview. If you have a public domain, use the HTTPS option below instead.

```bash
setup=$(curl -fsSL https://github.com/mdaninas/infrastructure-dashboard-setter/releases/latest/download/install.sh) && bash -c "$setup"
```

The [installer](../install.sh) downloads the [latest VM package](https://github.com/mdaninas/infrastructure-dashboard-setter/releases/latest), verifies its SHA-256 checksum, extracts it to `~/llm-dashboard`, and runs `init.sh`. It installs Docker and Compose if needed, loads the bundled dashboard and Caddy images, and waits for `/api/health` to respond before showing the dashboard URL.

<details>
<summary>Install with a public HTTPS domain</summary>

Point your domain to the VM's external IP and allow inbound TCP ports 80 and 443. Replace `llm.example.org` with your domain, without `https://`, in the command below.

```bash
setup=$(curl -fsSL https://github.com/mdaninas/infrastructure-dashboard-setter/releases/latest/download/install.sh) && bash -c "$setup" -- llm.example.org
```

[Caddy](https://caddyserver.com/docs/automatic-https) obtains the HTTPS certificate. For an existing private installation, see [how to change the access settings](#update-and-back-up).

</details>

<details>
<summary>Install manually or use a package you already downloaded</summary>

If you copied both release files into your home directory, skip the two `curl` lines. When `init.sh` asks for a domain, press Enter for private access or enter your domain for HTTPS.

```bash
cd "$HOME"
base=https://github.com/mdaninas/infrastructure-dashboard-setter/releases/latest/download
pkg=llm-dashboard-linux-amd64.tar.gz

curl -fSL "$base/$pkg" -o "$pkg" &&
curl -fsSL "$base/$pkg.sha256" -o "$pkg.sha256" &&
sha256sum -c "$pkg.sha256" &&
tar -xzf "$pkg" &&
bash llm-dashboard/init.sh
```

</details>

### 2. Open the dashboard

Once the installer prints a URL, follow the instructions for [Cloud Shell](#cloud-shell-web-preview), [a local SSH tunnel](#ssh-from-your-own-computer), or [a public domain](#public-https).

#### Cloud Shell Web Preview

The [Cloud Shell SSH command](#connect-over-ssh) already opened the tunnel. Skip the installer's `localhost:18080` instructions. **On the VM**, let Caddy accept the preview hostname while keeping the web ports bound to the VM's loopback address.

```bash
cd ~/llm-dashboard &&
sudo env CADDY_SITE=:80 CADDY_BIND=127.0.0.1 \
  docker compose up -d --no-deps caddy
```

In the **Cloud Shell toolbar**, click **Web Preview → Preview on port 8080**. [Web Preview](https://docs.cloud.google.com/shell/docs/using-web-preview) opens a new browser tab through your Google account. Return to the SSH terminal to [get your password](#3-sign-in).

The command overrides Caddy's hostname for the running container and leaves `.env` unchanged. Repeat it after running the installer or `init.sh` again. Keep `CADDY_SITE=http://localhost` in `.env` for private installs.

#### SSH from your own computer

If you connected directly from your computer, run this command **in a local terminal**. Replace `USER` and `VM_IP` with the SSH username and address you use to reach the VM.

```bash
ssh -N -L 18080:127.0.0.1:80 -o ExitOnForwardFailure=yes USER@VM_IP
```

Keep the tunnel open and visit [http://localhost:18080](http://localhost:18080/#instances) in your browser.

#### Public HTTPS

Open the HTTPS address printed by the installer. You can close the SSH session after retrieving your password.

### 3. Sign in

**On the VM**, display the generated password in a private terminal.

```bash
grep '^APP_PASSWORD=' ~/llm-dashboard/.env
```

Copy the value after `=` into the password field and select **Masuk** (Sign in). Save the password in a password manager. The guide uses the Indonesian button names you will see on screen, with English translations.

**Choose your first model.** [Hugging Face](../README.md#try-hugging-face) is the shortest path if you already have a token. Choose [Cloud Run](cloud-run.md#deploy-to-cloud-run) to run a model in your own Google Cloud project. Installing the dashboard alone creates no Cloud Run services.

### Reconnect or stop the VM

For a [dedicated Compute Engine host](#host-on-compute-engine), run these commands **in Cloud Shell** with the same project selected. If your prompt still shows `@llm-dashboard`, type `exit` to close the tunnel and return to Cloud Shell. **Closing SSH leaves the VM running.**

| Goal | What to do |
| --- | --- |
| Reopen a running dashboard | [Reconnect over SSH](#connect-over-ssh), then select **Web Preview → Preview on port 8080**. |
| Stop the VM | `gcloud compute instances stop llm-dashboard --zone=asia-southeast2-a` |
| Start it again | `gcloud compute instances start llm-dashboard --zone=asia-southeast2-a`, then reconnect over SSH and open Web Preview. |

The containers restart automatically and reuse the saved data. [Disk charges continue while the VM is stopped](https://docs.cloud.google.com/compute/docs/instances/stop-start-instance). Any Cloud Run services you deployed are independent of the VM.

## Update and back up

These steps apply to the VM package. For a dashboard running directly in Cloud Shell, use the [Cloud Shell update and backup instructions](../README.md#google-cloud-quickstart).

**Install a newer release.** Back up your data, then rerun the [one-line command](#1-download-and-install) as the same SSH user. It reuses your existing `.env`, access settings, password, and Docker volumes. The installer stops if `~/llm-dashboard` contains a source checkout.

**Apply configuration changes.** After editing `~/llm-dashboard/.env`, run `bash ~/llm-dashboard/init.sh`. This reuses the package already on the VM. To switch from SSH to HTTPS, set the following values with your own domain. A public domain needs an `APP_PASSWORD` of at least 12 characters. Update the OAuth redirect URI in Google and the dashboard if you use OAuth.

```dotenv
CADDY_SITE=llm.example.org
CADDY_BIND=0.0.0.0
COOKIE_SECURE=true
```

**Back up your data.** [**Pengaturan → Cadangan data**](dashboard.md#back-up-and-restore-data) downloads chats, providers and VM records as one encrypted file.

**Copy the whole installation.** From `~/llm-dashboard`, run `sudo docker compose stop app`, copy the entire `llm-dashboard_dashboard-data` volume and the `.env` file to protected storage, then run `sudo docker compose start app`. Keep the database and its secret key together. Backups can contain conversations, tokens, and passwords.

> **Avoid `docker compose down -v`.** The `-v` flag deletes the volumes containing dashboard data and Caddy certificates.
