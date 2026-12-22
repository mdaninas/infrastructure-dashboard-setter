#!/bin/bash
# Installs the Google Cloud Ops Agent once. Later boots exit at the marker.
set -euo pipefail
marker=/var/lib/llmd-ops-agent
if [[ -e "$marker" ]]; then exit 0; fi
export DEBIAN_FRONTEND=noninteractive
export NEEDRESTART_MODE=a
dir=$(mktemp -d)
cd "$dir"
install_agent() {
  command -v curl >/dev/null || { apt-get update && apt-get install -y curl ca-certificates; } || return 1
  curl -fsSL --proto '=https' --retry 3 https://dl.google.com/cloudagents/add-google-cloud-ops-agent-repo.sh -o repo.sh || return 1
  bash repo.sh --also-install
}
# Automatic updates can hold the package lock during the first boot.
for attempt in {1..10}; do
  if install_agent; then break; fi
  if [[ "$attempt" == 10 ]]; then exit 1; fi
  sleep 30
done
# Agent metrics are billed by volume above a free monthly amount. Keep only what the
# dashboard shows and Compute Engine does not already record. No logs are collected.
cat >/etc/google-cloud-ops-agent/config.yaml <<'CONFIG'
logging:
  service:
    pipelines:
      default_pipeline:
        receivers: []
metrics:
  processors:
    metrics_filter:
      type: exclude_metrics
      metrics_pattern:
      - agent.googleapis.com/cpu/*
      - agent.googleapis.com/interface/*
      - agent.googleapis.com/network/*
      - agent.googleapis.com/processes/*
      - agent.googleapis.com/swap/*
      - agent.googleapis.com/disk/bytes_used
      - agent.googleapis.com/disk/io_time
      - agent.googleapis.com/disk/merged_operations
      - agent.googleapis.com/disk/operation_count
      - agent.googleapis.com/disk/operation_time
      - agent.googleapis.com/disk/pending_operations
      - agent.googleapis.com/disk/read_bytes_count
      - agent.googleapis.com/disk/weighted_io_time
      - agent.googleapis.com/disk/write_bytes_count
      - agent.googleapis.com/memory/bytes_used
      - agent.googleapis.com/gpu/memory/*
      - agent.googleapis.com/gpu/processes/*
CONFIG
systemctl restart google-cloud-ops-agent
touch "$marker"
