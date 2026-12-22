# Run in Cloud Shell

Install the dashboard with the [quickstart](../README.md#google-cloud-quickstart) first. This page covers updates, passwords, backups, and how the launcher works.

**Update from GitHub.** Each push to `main` starts the [release workflow](https://github.com/mdaninas/infrastructure-dashboard-setter/actions/workflows/package.yml). Once it succeeds, press `Ctrl+C` in the dashboard terminal and run this command. It verifies the latest published package, replaces the cached server with its embedded web interface, and starts it using your existing password and database.

```sh
python3 ~/cloudshell.py --update
```

Reload Web Preview to see the changes. During a build, the previous successful release remains available. To update the launcher itself, repeat step 1.

**Restart without downloading.** In a new Cloud Shell session, run the following command and reopen [Web Preview](https://docs.cloud.google.com/shell/docs/using-web-preview).

```sh
python3 ~/cloudshell.py
```

| Task | Command or location |
| --- | --- |
| Use a different preview port | `python3 ~/cloudshell.py --port 8081`, then select port 8081 in Web Preview |
| See a forgotten password | Run `cat ~/.local/share/llm-dashboard/password` in a private terminal |
| Choose a new password | Stop the process, delete `~/.local/share/llm-dashboard/password`, then restart. Your data stays and every open session is signed out |
| Back up the workspace | Stop the process and securely copy `~/.local/share/llm-dashboard/` including the database, secret key, and password file |

The launcher verifies the release archive against its SHA-256 checksum, extracts the Linux x86_64 binary, and binds it to `127.0.0.1`. It disables power controls for the host. The dashboard asks `gcloud` for short-lived tokens of your Cloud Shell account and never stores them. Anyone signed in to the dashboard can deploy and call Cloud Run models with that account. The login password is stored in a private file under your home directory. Anyone with access to that directory can read it.

> [!NOTE]
> Cloud Shell ends idle sessions. The dashboard goes offline when the session ends. Your files persist in a [standard Cloud Shell home directory](https://docs.cloud.google.com/shell/docs/how-cloud-shell-works) across sessions and projects, subject to [storage and inactivity limits](https://docs.cloud.google.com/shell/docs/quotas-limits). Use standard mode to keep your data. Any separately deployed resources keep their own lifecycle and billing.
