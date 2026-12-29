# Optional infrastructure tools

These tools require the full source checkout. Expand only the sections you need.

<details>
<summary>Create a Compute Engine VM with a static IP, public HTTPS ports, and power controls</summary>

Run the following commands from an operator machine with Bash and the Google Cloud CLI. Replace `your-project-id` with a project that has active billing. Your account needs permission to create VMs, external IPs, firewall rules, service accounts, and custom roles. **These commands create billable resources.**

```bash
export GCP_PROJECT=your-project-id
export GCP_INSTANCE=llm-dashboard-vm
export GCP_ZONE=asia-southeast2-a
bash deploy/gcp/create-vm.sh cpu
```

The CPU profile uses a Debian `e2-standard-4` VM. For a custom VPC, set `GCP_NETWORK` and `GCP_SUBNET` before running the script. The subnet must be in the VM's region.

The script reserves a static IP, opens ports 80 and 443 for the tagged VM, and grants its service account permission to read, start, and stop that instance through the `vmPowerOperator` role. Cloud Run deployment requires [separate permissions](cloud-run.md#google-cloud-permissions).

Point your domain's DNS A record to the printed IP, arrange SSH access, then [install the package](host-on-vm.md#install-on-a-vm) on the VM. See [instance IAM bindings](https://docs.cloud.google.com/sdk/gcloud/reference/compute/instances/add-iam-policy-binding).

</details>

<details>
<summary>Run vLLM on an NVIDIA GPU</summary>

For a new GPU VM, check [available GPU zones](https://docs.cloud.google.com/compute/docs/regions-zones/gpu-regions-zones) and your quota. Set the same project and instance variables as in the CPU example. Choose a CUDA image family, then run **one** GPU profile in place of the CPU profile.

```bash
gcloud compute images list --project=deeplearning-platform-release \
  --filter='family~common-cu AND status=READY' --format='table(family,name)'
export GCP_GPU_IMAGE_FAMILY=your-image-family
export GCP_ZONE=asia-southeast2-a
bash deploy/gcp/create-vm.sh t4
```

The T4 profile uses an `n1-standard-8` VM with one T4. For an L4 on a `g2-standard-8` VM, choose a supported zone and use the `l4` profile.

On the GPU host, verify that `nvidia-smi -L` works. In the full source directory, configure `.env` with a password, access settings, and `VLLM_MODEL`. Run `bash deploy/gcp/setup-vm.sh gpu` for both installation and updates. The script installs the [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html) if needed.

For a host that already has Docker and the toolkit, you can run Compose directly.

```bash
docker compose -f docker-compose.yml -f docker-compose.gpu.yml up -d --build
docker compose -f docker-compose.yml -f docker-compose.gpu.yml logs -f vllm
```

Choose a [vLLM image](https://docs.vllm.ai/en/stable/deployment/docker/) compatible with your CUDA driver using `VLLM_IMAGE`. The GPU configuration uses FP16, a separate model cache volume, and `VLLM_MAX_MODEL_LEN` to limit the context length.

</details>

<details>
<summary>Start and stop the dashboard VM with Starter</summary>

Starter is a separate Cloud Run web app that stays reachable when the dashboard VM is off. It uses a password stored in Secret Manager. The deployment script creates a publicly reachable sign-in page, so choose a strong, unique password. It needs at least 12 characters. Ten wrong passwords from one address block it for 10 minutes, and 100 wrong passwords from all addresses together block new addresses.

First, set up the dashboard with HTTPS and the instance-level `vmPowerOperator` role from `create-vm.sh`. On the operator machine, keep `GCP_PROJECT`, `GCP_ZONE`, and `GCP_INSTANCE` set to the target VM. Review the [Cloud Run source deployment requirements](https://docs.cloud.google.com/run/docs/deploying-source-code) and [Secret Manager setup](https://docs.cloud.google.com/run/docs/configuring/services/secrets).

```bash
export DASHBOARD_URL=https://llm.example.org
bash deploy/gcp/deploy-starter.sh
```

Enter the Starter password when prompted. Later runs reuse the stored password. If that one is shorter than 12 characters, the new revision does not start and the old one keeps running. Add a longer password, then run the script again.

```bash
read -rsp 'New Starter password: ' password && printf '%s' "$password" |
  gcloud secrets versions add llm-dashboard-starter-password --project="$GCP_PROJECT" --data-file=-
```

On the dashboard VM, set `STARTER_URL` to the printed URL and `GCP_ENABLE_POWER=true` in `~/llm-dashboard/.env`. Run `bash ~/llm-dashboard/init.sh` to apply the settings.

Use **Server** to configure idle shutdown or type `STOP` to stop the VM manually. In Starter, click **Hidupkan VM** (Start VM). Once the VM is running and the health check passes, click **Buka dashboard** (Open dashboard). The CLI alternative is `bash deploy/gcp/vm-power.sh status`, with `start` and `stop` also available.

To test Starter locally, start the dashboard first. In another terminal, run the following command and open [http://127.0.0.1:8081](http://127.0.0.1:8081).

```bash
GCP_FAKE=1 PORT=8081 STARTER_PASSWORD='local-test-only' DASHBOARD_URL=http://127.0.0.1:8080 \
  cargo run --locked --manifest-path starter/Cargo.toml
```

`GCP_FAKE=1` simulates VM power controls only. Model deployments still use real Google Cloud services. For a fixed schedule, see [Compute Engine instance schedules](https://docs.cloud.google.com/compute/docs/instances/schedule-instance-start-stop).

</details>
