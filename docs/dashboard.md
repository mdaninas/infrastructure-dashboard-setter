# Use the dashboard

## Dashboard pages

| Page | What you can do |
| --- | --- |
| **Daftar VM** | See how many VMs are active and search every VM in the project by name, machine type, zone or status. |
| **Native VM** | Create and manage [plain VMs](#create-a-vm-without-a-model) and copy their SSH commands. |
| **LLM VM** | Deploy and manage models on [Compute Engine](compute-engine-models.md#deploy-a-model-to-compute-engine) and [Cloud Run](cloud-run.md#deploy-to-cloud-run), [estimate model requirements](compute-engine-models.md#estimate-model-requirements), and open their chats. |
| **Provider** | Connect Hugging Face or another OpenAI-compatible server, test it, and open a chat. |
| **Server** | Monitor the dashboard server's CPU, memory, disk and GPU, and configure optional VM power controls. Hidden from the navigation in Cloud Shell, where the **Cloud Shell** status in the header still opens it. |
| **Pengaturan** | Choose the system, light or dark theme, and sign out. |

Chat has no navigation entry. Select **Buka Chat** on a deployment in **LLM VM** to open its own conversation history. For external models, use **Provider → Buka Chat**.

Usage rings on **Server** turn amber at 75% and red at 90%. On phones, the navigation moves to tabs at the bottom, chat history opens from the clock button, and each VM in the inventory appears as a labeled block.

## View existing VMs

The dashboard opens on **Daftar VM** (VM list). The summary shows how many VMs are active, with one colored block per VM. Next to it are the running **Native VM** and ready **LLM VM** counts, which link to their pages. A dash means that the data has not loaded.

The inventory table lists Compute Engine instances across zones in the selected project, newest first, including stopped machines. Search by name, zone, or machine type, filter with **Aktif**, **Proses** or **Mati**, or select a VM name to [monitor it](#monitor-a-vm). The **Jenis** (type) column marks VMs created by this dashboard as **Native VM** or **LLM VM** and links to the page that controls them. Other VMs are listed as **Lainnya** and are view-only. The list updates every 15 seconds while the page is open, or select **Segarkan**.

- In Cloud Shell, the launcher reads the [project selected in the console](https://docs.cloud.google.com/shell/docs/how-cloud-shell-works) at startup. It uses [gcloud compute instances list](https://docs.cloud.google.com/sdk/gcloud/reference/compute/instances/list) under your authorized Cloud Shell account. Restart the launcher after switching projects. People signed in to this dashboard can see that inventory.
- On other hosts, [connect Google Cloud](cloud-run.md#connect-google-cloud) and select or enter a project. The dashboard uses the [Compute Engine aggregated list API](https://docs.cloud.google.com/compute/docs/reference/rest/v1/instances/aggregatedList). Enable the Compute Engine API and grant the selected identity `compute.instances.list`. A connection error and an empty project have separate messages.

Status labels in the VM and deployment lists are green for running or ready, amber for work in progress, red for failed, and gray for stopped.

## Monitor a VM

Select a VM name in **Daftar VM**. The page shows current CPU, memory, disk space and GPU use, charts for the last hour, 6 hours, 24 hours or 7 days, and the VM's machine type, IP addresses and start time. It refreshes every minute while open. Google publishes the data with a delay of a few minutes, and a gap in a chart means that no data was recorded, for example while the VM was off. **Buka di Google Cloud** opens the VM in the console.

| Data | Requirement |
| --- | --- |
| CPU, network and disk activity | None. Compute Engine records them for every VM |
| Memory | None on E2 machines. Other machines need the Ops Agent |
| Disk space and GPU | [Ops Agent](https://docs.cloud.google.com/monitoring/agent/ops-agent/installation) in the VM |

The Ops Agent also needs [credentials to send metrics](https://docs.cloud.google.com/monitoring/agent/ops-agent/authorization), such as a service account with the Monitoring Metric Writer role. VMs created by this dashboard have no service account, so attach one before you install the agent.

The dashboard reads the [Cloud Monitoring API](https://docs.cloud.google.com/monitoring/custom-metrics/reading-metrics). If the API is off, a Cloud Shell dashboard offers **Aktifkan Cloud Monitoring API** and asks for confirmation. The account needs `compute.instances.get`, `monitoring.timeSeries.list` and `serviceusage.services.use`. Reads are [free for the first 1 million time series per billing account](https://cloud.google.com/products/observability/pricing). Each refresh returns at most 10.

## Create a VM without a model

Open **Native VM** to launch an empty Compute Engine VM and install your own software. It needs the [Cloud Shell dashboard](../README.md#google-cloud-quickstart) in standard mode. Elsewhere, the page previews machines and local cost estimates only.

1. Select **Buat VM**. Choose a name, operating system (Ubuntu 26.04, 24.04 or 22.04 LTS, Debian 13 or 12), region, zone, machine and a boot disk of 10–1,000 GB. Machines range from the shared-core `e2-micro` to `e2-standard-16`, plus T4, L4 and A100 GPUs where the region offers them.
2. Review the hourly and monthly estimate. CPU machines fall back to local rates if live pricing is unavailable. GPU machines need live prices and one available GPU in the regional and global quota.
3. Confirm the cost and click **Buat VM**. The dashboard enables the Compute Engine and IAP APIs, adds a firewall rule for SSH from IAP (`35.235.240.0/20`, port 22) for this VM, and creates it.
4. When the card shows **Aktif**, use **Salin perintah SSH** and run the command in Cloud Shell. Your account needs permission to [connect through IAP](https://docs.cloud.google.com/compute/docs/connect/ssh-using-iap) and manage the VM's SSH keys.
5. **Matikan**, **Nyalakan** and **Hapus VM** work as they do for model VMs. Deleting a VM permanently removes its boot disk and firewall rule.

The dashboard installs nothing on these VMs, including NVIDIA drivers, and does not list them as chat models. They have an ephemeral external IP, no attached service account, and block project-wide SSH keys. Rules already in your default network, such as `default-allow-ssh`, also apply. To serve web traffic, add your own firewall rule.
