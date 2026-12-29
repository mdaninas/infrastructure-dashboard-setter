# Use the dashboard

## Dashboard pages

| Page | What you can do |
| --- | --- |
| **Daftar VM** | See how many VMs are active and search every VM in the project by name, machine type, zone or status. |
| **Native VM** | Create and manage [plain VMs](#create-a-vm-without-a-model) and copy their SSH commands. |
| **LLM VM** | Deploy and manage models on [Compute Engine](compute-engine-models.md#deploy-a-model-to-compute-engine) and [Cloud Run](cloud-run.md#deploy-to-cloud-run), [estimate model requirements](compute-engine-models.md#estimate-model-requirements), and open their chats. |
| **Provider** | Connect Hugging Face or another OpenAI-compatible server, test it, and open a chat. |
| **Server** | Monitor the dashboard server's CPU, memory, disk and GPU, and configure optional VM power controls. Hidden from the navigation in Cloud Shell, where **Pengaturan** links to it. |
| **Pengaturan** | Choose the system, light or dark theme, [back up and restore data](#back-up-and-restore-data), [get a notice when a VM is ready](#get-a-notice-when-a-vm-is-ready), [check for a new version](#check-for-a-new-version), and sign out. |

Chat has no navigation entry. Select **Buka Chat** on a deployment in **LLM VM** to open its own conversation history. For external models, use **Provider → Buka Chat**. The message box stays closed until a VM, Cloud Run model, or connected provider can answer.

An answer belongs to the server. You can open another page or close the tab while the model writes, and the finished answer is in the conversation when you return. Only the stop button ends it early. If you stop the dashboard with Ctrl+C, close its terminal or stop its container, the part written so far is kept.

- An answer can take up to an hour. It ends sooner when the model sends nothing for 10 minutes.
- Photos are reduced to at most 1,600 pixels on the longest side before they are sent. Photos in older chats are reduced the next time you send a message there. A conversation can hold about 30 MB.
- The same chat can be open in two tabs. If one is behind, sending from it loads the newer messages first and keeps your text in the message box, so nothing is overwritten.
- The search button in the chat history (Ctrl or ⌘ + K) finds titles and message text. **•••** → **Sematkan di atas** keeps a chat at the top of the list.

Usage rings on **Server** turn amber at 75% and red at 90%. On phones, the navigation moves to tabs at the bottom, chat history opens from the clock button, and each VM in the inventory appears as a labeled block.

## View existing VMs

The dashboard opens on **Daftar VM** (VM list). The summary shows how many VMs are active, with one colored block per VM. Next to it are the running **Native VM** and ready **LLM VM** counts, which link to their pages. A dash means that the data has not loaded.

**Perkiraan biaya** adds up the estimated hourly cost of the listed VMs, and the **Biaya** column shows it per VM. A stopped VM counts only its disk. The estimate uses the dashboard's built-in regional rates and assumes balanced disks, so your bill can differ. It excludes data transfer, discounts and taxes. A dash marks a VM that the dashboard cannot price: Spot VMs, other machine types and regions, and N1 machines without exactly one T4.

The inventory table lists Compute Engine instances across zones in the selected project, newest first, including stopped machines. Search by name, zone, or machine type, filter with **Aktif**, **Proses** or **Mati**, or select a VM name to [monitor it](#monitor-a-vm). The **Jenis** (type) column marks VMs created by this dashboard as **Native VM** or **LLM VM** and links to the page that controls them. Other VMs are listed as **Lainnya** and are view-only. The list updates every 15 seconds while the page is open, or select **Segarkan**.

- In Cloud Shell, the launcher reads the [project selected in the console](https://docs.cloud.google.com/shell/docs/how-cloud-shell-works) at startup. It reads the VMs from the [Compute Engine API](https://docs.cloud.google.com/compute/docs/reference/rest/v1/instances/aggregatedList) under your authorized Cloud Shell account. Restart the launcher after switching projects. People signed in to this dashboard can see that inventory.
- On other hosts, [connect Google Cloud](cloud-run.md#connect-google-cloud) and select or enter a project. The dashboard uses the [Compute Engine aggregated list API](https://docs.cloud.google.com/compute/docs/reference/rest/v1/instances/aggregatedList). Enable the Compute Engine API and grant the selected identity `compute.instances.list`. A connection error and an empty project have separate messages.

Status labels in the VM and deployment lists are green for running or ready, amber for work in progress, red for failed, and gray for stopped.

## Monitor a VM

Select a VM name in **Daftar VM**. The page shows current CPU, memory, disk space and GPU use, charts for the last hour, 6 hours, 24 hours or 7 days, and the VM's machine type, IP addresses and start time. It refreshes every minute while open. Google publishes the data with a delay of a few minutes, and a gap in a chart means that no data was recorded, for example while the VM was off. **Buka di Google Cloud** opens the VM in the console.

| Data | Requirement |
| --- | --- |
| CPU, network and disk activity | None. Compute Engine records them for every VM |
| Memory | None on E2 machines. Other machines need the Ops Agent |
| Disk space and GPU | [Ops Agent](https://docs.cloud.google.com/monitoring/agent/ops-agent/installation) in the VM |

To get these on a new VM, select [**Pasang Ops Agent untuk monitoring lengkap**](#install-the-ops-agent) when you create it. An existing VM needs [credentials to send metrics](https://docs.cloud.google.com/monitoring/agent/ops-agent/authorization), such as a service account with the Monitoring Metric Writer role, before you install the agent yourself.

### Install the Ops Agent

The option is off by default in the **Native VM** and **LLM VM** forms. When you select it, the dashboard:

1. Enables the IAM, Cloud Resource Manager and Cloud Monitoring APIs.
2. Creates the service account `llmd-monitoring` once per project and grants it only [Monitoring Metric Writer](https://docs.cloud.google.com/iam/docs/roles-permissions/monitoring). Your account needs permission to create service accounts, change the project's IAM policy and use the service account (`iam.serviceAccounts.actAs`). Project owners have these.
3. Attaches the account to the VM with the `monitoring.write` scope and installs the agent on first boot. A failed installation is retried on the next boot and does not stop a model from starting.

The agent sends only memory, disk space and GPU utilization, once per minute, and no logs. Google [bills agent metrics by volume](https://cloud.google.com/products/observability/pricing) after the first 150 MiB per month for each billing account. A VM that is always on sends an estimated 5 to 20 MiB per month. GPU data also needs the NVIDIA driver, which model VMs install and plain VMs do not. After installing it on a plain VM, run `sudo systemctl restart google-cloud-ops-agent`.

Deleting a VM keeps the service account because other VMs can use it. When no VM needs it, delete `llmd-monitoring` in the console.

The dashboard reads the [Cloud Monitoring API](https://docs.cloud.google.com/monitoring/custom-metrics/reading-metrics). If the API is off, a Cloud Shell dashboard offers **Aktifkan Cloud Monitoring API** and asks for confirmation. The account needs `compute.instances.get`, `monitoring.timeSeries.list` and `serviceusage.services.use`. Reads are [free for the first 1 million time series per billing account](https://cloud.google.com/products/observability/pricing). Each refresh returns at most 10.

## Back up and restore data

Open **Pengaturan → Cadangan data**. **Cadangkan data** asks for your dashboard password, because the file contains every API key, and downloads one `.lmv` file, encrypted with a password of at least 12 characters that you choose. Without that password, nobody can open the file, including you. **Pulihkan dari file** loads it into the same dashboard or a new one, for example to move from Cloud Shell to a VM.

| In the file | Not in the file |
| --- | --- |
| Chats, including pasted images | The Google sign-in. Connect it again if the dashboard does not run in Cloud Shell |
| Providers with their API keys and the Hugging Face Hub token | Keys set through environment variables or `.env` |
| Records of your VMs and Cloud Run models, including each VM's API key | The machines, their disks and downloaded models. They stay in Google Cloud |

- Restoring adds what is missing. It never overwrites or deletes anything, so you can repeat it. A provider that lost its key gets it back if its address is the same.
- A restored VM is checked in Google Cloud before you can use it. An action that was running when you made the backup, such as a deletion, is not repeated.
- VMs appear only for the project and Google account that created them. Do not manage the same VMs from two dashboards at once.
- Cloud Run models are restored only into a dashboard that has none of its own.
- A backup can hold up to 256 MB.

## Get a notice when a VM is ready

Setting up a model VM can take a while. The dashboard shows a notice when a VM it is setting up becomes ready or fails, on any page. To also get a browser notification while you use another tab, select **Pengaturan → Notifikasi VM → Aktifkan notifikasi**, or **Beri tahu saat siap** on the card of the new VM. The dashboard tab must stay open. It needs HTTPS or localhost, and Chrome on Android does not support it.

## Check for a new version

**Pengaturan → Versi** shows the installed release. When a newer one exists, the settings icon gets a red dot and the panel shows how to update. In Cloud Shell, press Ctrl+C and run `python3 ~/cloudshell.py --update`. On a VM, follow [Update and back up](host-on-vm.md#update-and-back-up). The dashboard never updates itself.

To compare versions, the server asks GitHub for the latest release at most every six hours, while someone uses the dashboard. The request contains no data about you or your project. A build from source shows no version and does not contact GitHub.

## Stop a VM automatically

Both settings work while the dashboard and Cloud Shell are closed. A stopped VM keeps its disk, which is still billed.

**Mati jika tidak dipakai** in the **LLM VM** form turns the VM off after 15 minutes to 4 hours without requests to the model. The default is 1 hour.

- Chat and [calls from other apps](compute-engine-models.md#use-the-model-from-another-app) count as use. Status checks from the dashboard do not. The VM stays on while the model is being installed or is still answering.
- The countdown restarts each time the VM starts. **Nyalakan** lets you change the time or turn it off.
- A small timer inside the VM does the check, so it exists only on VMs created with this release or later.

**Mati otomatis setelah menyala** in both VM forms limits how long a VM runs, from 1 hour to 7 days. The default is 8 hours for **LLM VM** and no limit for **Native VM**. Google enforces it with [`--max-run-duration`](https://docs.cloud.google.com/compute/docs/instances/limit-vm-runtime).

- The VM stops even while it is in use.
- The countdown restarts each time the VM starts. **Nyalakan** lets you pick a different limit first.
- Google changes the limit only on a stopped VM. To extend a running VM, stop it and start it with a new limit.
- The limit of a [Spot VM](#use-a-spot-vm) is fixed when you create it.
- The VM card and **Daftar VM** show the stop time, including limits set in the Google Cloud console.

## Use a Spot VM

**Pakai Spot VM supaya lebih murah** in both VM forms creates a [Spot VM](https://docs.cloud.google.com/compute/docs/instances/spot). Google offers these at up to 91% off, but can stop one at any time when it needs the capacity, and does not guarantee that one is available.

- The disk is kept and still billed. When Google takes the VM back, its card says so and **Nyalakan** starts it again if there is capacity. It does not restart by itself, and an answer that was being written ends early.
- The form shows the standard price as an upper limit, because Spot prices change. **Daftar VM** shows a dash instead of a cost.
- A Spot GPU uses your standard GPU quota. Once Google has granted the project a separate Spot (preemptible) quota, only that one counts, and the form checks it. **Ajukan kenaikan kuota** requests the standard quota.
- The choice is fixed when you create the VM.

## Read the startup log

**Lihat log** on a VM card shows what the VM wrote while it started, which helps when it shows **Gagal**. It displays the lines of the setup script. **Tampilkan semua baris** adds those of the operating system. For model VMs created with this release or later, a failed setup also adds the last lines of the model server. The VM's API key and signed download links are removed.

The log comes from the [serial console](https://docs.cloud.google.com/compute/docs/troubleshooting/viewing-serial-port-output), of which Google keeps the last 1 MB. The account needs `compute.instances.getSerialPortOutput`.

## Create a VM without a model

Open **Native VM** to launch an empty Compute Engine VM and install your own software. It needs the [Cloud Shell dashboard](../README.md#google-cloud-quickstart) in standard mode. Elsewhere, the page previews machines and local cost estimates only.

1. Select **Buat VM**. Choose a name, operating system (Ubuntu 26.04, 24.04 or 22.04 LTS, Debian 13 or 12), region, zone, machine and a boot disk of 10–1,000 GB. Machines range from the shared-core `e2-micro` to `e2-standard-16`, plus T4, L4 and A100 GPUs where the region offers them.
2. Optionally set [**Mati otomatis setelah menyala**](#stop-a-vm-automatically). Plain VMs have no limit by default.
3. Review the hourly and monthly estimate. CPU machines fall back to local rates if live pricing is unavailable. GPU machines need live prices and one available GPU in the regional and global quota.
4. Confirm the cost and click **Buat VM**. The dashboard enables the Compute Engine and IAP APIs, adds a firewall rule for SSH from IAP (`35.235.240.0/20`, port 22) for this VM, and creates it.
5. When the card shows **Aktif**, use **Salin perintah SSH** and run the command in Cloud Shell. Your account needs permission to [connect through IAP](https://docs.cloud.google.com/compute/docs/connect/ssh-using-iap) and manage the VM's SSH keys.
6. **Matikan**, **Nyalakan** and **Hapus VM** work as they do for model VMs. Deleting a VM permanently removes its boot disk and firewall rules.

The dashboard installs nothing on these VMs, including NVIDIA drivers, unless you select the [Ops Agent](#install-the-ops-agent), and does not list them as chat models. They have an ephemeral external IP, no attached service account without that option, and block project-wide SSH keys. A second rule blocks SSH from the internet for this VM, so `default-allow-ssh` in your default network does not open it. VMs created before this release keep their old rules. To allow SSH from your own address, add an allow rule for the VM's `llmd-` tag with a priority number below 65000. Other rules in your default network still apply. To serve web traffic, add your own firewall rule.
