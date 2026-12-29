# Troubleshooting

| Problem | What to check |
| --- | --- |
| Direct Cloud Shell preview is unavailable | In a second Cloud Shell tab, run `curl -fsS http://127.0.0.1:8080/api/health`. Look for `"ok":true`. If the session ended, restart the launcher. If another app uses port 8080, use `--port 8081` and preview that port. |
| SSH fails just after VM creation | Wait for Debian to finish booting, then retry. For connection diagnostics, run `gcloud compute ssh llm-dashboard --zone=asia-southeast2-a --troubleshoot` in Cloud Shell. |
| VM preview is blank or unreachable | Check that the [SSH tunnel](host-on-vm.md#connect-over-ssh) is open and the preview port is 8080. On the VM, run `curl -fsS http://localhost/api/health`. If it returns `"ok":true`, repeat the [Caddy command for Web Preview](host-on-vm.md#cloud-shell-web-preview). |
| SSH cannot forward port 8080 | Change `127.0.0.1:8080` to `127.0.0.1:8081` in the SSH command and choose port 8081 in Web Preview. Leave the VM destination at `127.0.0.1:80`. |
| `curl: command not found` | Run `sudo apt-get update && sudo apt-get install -y curl ca-certificates`, then retry the installer. |
| The checksum fails | Download the archive and its matching `.sha256` file from the same [release](https://github.com/mdaninas/infrastructure-dashboard-setter/releases) and verify again before extracting. |
| The installer reports a missing `images.tar` | Choose the asset named `llm-dashboard-linux-amd64.tar.gz`. GitHub's *Source code* archives only contain source files. |
| The private URL does not open | Keep the SSH tunnel running on your computer and open `http://localhost:18080`. If you change the local port, use that port in the browser too. |
| HTTPS is unavailable | Check that the domain points to the VM's external IP and that TCP ports 80 and 443 are reachable. Check the Caddy logs below. |
| Cloud Shell still asks to connect Google Cloud | In the Cloud Shell terminal, run `gcloud auth list` and check that an account is active. If none is, run `gcloud auth login`. Restart the launcher and click **Authorize** if Cloud Shell asks. |
| The project list is empty | Check project read access. For OAuth, enable the [Cloud Resource Manager API](https://console.cloud.google.com/apis/library/cloudresourcemanager.googleapis.com) in the project that owns your OAuth client. You can also enter the project ID manually. |
| Chat shows **Chat belum tersedia** | Deploy a model or connect a provider. A provider marked **Butuh API key** is enabled but has no key. If the page reports that the model server cannot be reached, start the server and select **Periksa lagi**. |
| A model VM shows **Gagal** after it was ready | The dashboard lost the connection three times in a row. It keeps checking every minute and reopens Chat by itself. If it stays, read the message on the card and check that the VM is running and that your account can [open IAP tunnels](https://docs.cloud.google.com/iap/docs/using-tcp-forwarding). |
| A new VM shows **Gagal** | Select **Lihat log** on the card and read the last lines. See [Read the startup log](dashboard.md#read-the-startup-log). |
| A model VM turned itself off | A [Spot VM](dashboard.md#use-a-spot-vm) can be stopped by Google, and its card says so. Otherwise it reached the time in **Mati jika tidak dipakai** or **Mati otomatis setelah menyala**. Select **Nyalakan** and pick [longer times](dashboard.md#stop-a-vm-automatically). |
| A VM card says that Google has run out of the machine | This is a shortage in that zone, not a quota problem. Select **Coba zona lain**, or retry later. See [No stock in a zone](compute-engine-models.md#request-gpu-quota). |
| Chat says that the conversation is too large | Its photos exceed about 30 MB in total. Start a new chat. |
| A backup does not open | The password is wrong or the file was cut off during download. There is no way to reset a backup password. |
| The dashboard exits and asks for `APP_PASSWORD` | It listens on a network address without a password, or with one shorter than 12 characters. Set a longer `APP_PASSWORD`, or use `BIND=127.0.0.1:8080` for local use. |
| A provider lost its API key after a restore | Provider credentials are encrypted with the dashboard's secret key. Restore the matching `.secret_key` file or `SECRET_KEY` value, restore a [backup file](dashboard.md#back-up-and-restore-data), or enter the API key again. |
| The model is ready but Chat returns a permission error | Check the calling service account's Cloud Run Invoker role and, for OAuth, the user's token creation role. |

To check the containers and their latest logs, run these commands on the VM.

```bash
cd ~/llm-dashboard
sudo docker compose ps
sudo docker compose logs --tail=50 app caddy
```
