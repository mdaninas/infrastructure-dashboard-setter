# Deploy to Cloud Run

Open **LLM VM → Model di Cloud Run**. Choose **Qwen2.5 0.5B** or **SmolLM2 360M**. Each model runs on its own private Cloud Run service using Ollama. The service runs at most one instance with 2 vCPUs and 4 GiB of memory, and can scale to zero when idle.

> **Shared access and costs**
>
> Everyone who can sign in to this dashboard can use its Google Cloud connection. Share the password only with trusted operators. Deploying a service, testing a connection, or sending a prompt can incur Google Cloud charges.

## Connect Google Cloud

The dashboard connects automatically when it runs in Cloud Shell or on a VM with a service account. Otherwise, sign in with Google.

**In Cloud Shell — automatic.** The [launcher](../README.md#google-cloud-quickstart) uses the account that `gcloud` is authorized for. The page shows **Terhubung otomatis lewat Cloud Shell** (Connected automatically through Cloud Shell) with that account. [Create a service](#create-and-test-a-service). To use another account, run `gcloud auth login` and `gcloud config set account ACCOUNT`, then refresh the page. If you connect a Google account through OAuth, it takes precedence.

**Option A — Use the VM's service account.** On Compute Engine, attach a service account to the VM, use the `cloud-platform` access scope, and grant the [permissions below](#google-cloud-permissions). When you see **Identitas server Google Cloud** (Google Cloud server identity), [create a service](#create-and-test-a-service).

The dashboard only shows this identity when the VM's service account has the `cloud-platform` scope.

**Option B — Sign in with Google.** Use this when hosting elsewhere or when you want a different Google identity.

1. Click **Siapkan login Google** (Set up Google sign-in). In Cloud Shell, or if the VM already has a service account, expand **Gunakan akun Google lain** (Use another Google account) first.
2. In [Google Auth Platform](https://console.cloud.google.com/auth/clients), configure the consent screen and create a **Web application** OAuth client. If the app is in testing, add your account under **Audience**.
3. Copy the exact redirect URI shown by the dashboard into **Authorized redirect URIs**. A hosted dashboard might use `https://llm.example.org/oauth/google/callback`.
4. Enter the client ID and client secret in the dashboard. Click **Simpan konfigurasi** (Save configuration).
5. Click **Hubungkan akun Google** (Connect Google account), then **Lanjutkan ke Google** (Continue to Google). Review and approve the requested permissions.

For server-managed OAuth, set `GOOGLE_OAUTH_CLIENT_ID`, `GOOGLE_OAUTH_CLIENT_SECRET`, and `GOOGLE_OAUTH_REDIRECT_URI` in `.env`. See Google's [web server OAuth guide](https://developers.google.com/identity/protocols/oauth2/web-server).

## Google Cloud permissions

Use a project with active billing. Ask your Google Cloud administrator to check the following access for your chosen connection.

| Task | Who needs access | Role or permission |
| --- | --- | --- |
| Create, view, and delete services | Cloud Shell account, VM service account, or connected Google user | Cloud Run Developer on the project |
| Assign the model's runtime identity | Same deployer | Service Account User on the runtime service account |
| Call a private model | Cloud Shell account, VM service account, or the service account used for OAuth calls | Cloud Run Invoker on the service or project |
| Request an identity token with OAuth | Connected Google user | Service Account OpenID Connect Identity Token Creator on the calling service account |
| Enable missing APIs | Person or account enabling them | `serviceusage.services.enable` on the project |

To choose specific accounts, set `CLOUD_RUN_SERVICE_ACCOUNT` for the model and `CLOUD_RUN_INVOKER_SERVICE_ACCOUNT` for calls made through OAuth. For details, see [private service authentication](https://docs.cloud.google.com/run/docs/authenticating/service-to-service), [service account permissions](https://docs.cloud.google.com/iam/docs/service-account-permissions), and [enabling APIs](https://docs.cloud.google.com/service-usage/docs/enable-disable).

## Create and test a service

1. Click **Deploy model** and select a project. To enter one manually, choose **Masukkan Project ID lain…** and use a project ID such as `team-models-123`. The numeric project number will fail validation.
2. Review the billing and API checks. If prompted, select **Aktifkan API yang diperlukan** (Enable required APIs), then **Ya, aktifkan API** (Confirm). OAuth calls also need the IAM Service Account Credentials API. Keep the dialog open while the dashboard checks activation automatically. If the check times out, select **Periksa lagi**. If Google denies activation, check the account's [project permissions](#google-cloud-permissions).
3. Once **Cloud Run API aktif** appears, choose a region, service name, and model. Review the resources and cost confirmation, then click **Buat layanan Cloud Run** (Create Cloud Run service). If the new API setting takes time to reach Cloud Run, the dashboard retries for up to two minutes.
4. Wait for **Siap** (Ready), then select **Pakai di Chat** (Use in Chat). The first reply can take a few minutes because a new instance downloads the model weights.

The dashboard saves deployment status in SQLite and resumes monitoring after a restart. **Disconnecting Google leaves deployed services running.** It also revokes the dashboard's OAuth access at Google. To remove a service, click **Hapus** (Delete), enter its exact name, and confirm with **Hapus deployment** (Delete deployment).
