# Disk-Space Guardian Agent

The **Disk-Space Guardian Agent** monitors disk-space health across Amaraki Kubernetes clusters, namespaces, PVCs, database roles, nodes, and ProxBox storage. It reuses the existing `amaraki` Rust binary (via `--disk-guardian` / `--disk-guardian-dry-run` CLI flags or HTTP API routes).

## Safety Policy (Out of Scope)

- **Never deletes** PVCs, PVs, or database data. Unreferenced archive PVCs are only **annotated** (`amaraki.io/disk-guardian-status: disabled`).
- **Never opens PRs or auto-merges** changes. Uncertain deletions and missing/failed backups create **GitHub issues** labeled `disk-space-guardian` and `needs-review` for manual operator review.

## Execution Modes

1. **Scheduled CronJob (recommended on all clusters)**:
   ```bash
   helm upgrade --install disk-space-guardian ./deploy/helm/disk-space-guardian \
     -n amaraki --create-namespace
   ```
   Runs `amaraki --disk-guardian` daily (`0 6 * * *` by default) with least-privilege RBAC and non-root read-only filesystem security context.
2. **CLI direct / dry-run**:
   - `amaraki --disk-guardian`
   - `amaraki --disk-guardian-dry-run` (no PVC annotations, no Slack posts, no GitHub issues; full audit report printed/logged)
3. **Authenticated HTTP API**:
   - `GET /api/disk-guardian/config` — sanitized active configuration (no secret values)
   - `GET /api/disk-guardian/status` — last cached `GuardianReport`
   - `POST /api/disk-guardian/run` — trigger an on-demand scan

## Configuration (`values.yaml` / Environment Variables)

| Helm Value | Env Var | Default | Description |
| --- | --- | --- | --- |
| `guardian.pvcArchiveClass` | `GUARDIAN_PVC_ARCHIVE_CLASS` | `archive` | StorageClass inspected for unreferenced PVCs |
| `guardian.usageThresholdPercent` | `GUARDIAN_USAGE_THRESHOLD_PERCENT` | `80` | DB role storage alert threshold (%) |
| `guardian.nodeFreeSpaceThresholdGB` | `GUARDIAN_NODE_FREE_SPACE_THRESHOLD_GB` | `15` | Node/ProxBox low free space threshold (GB) |
| `guardian.nodeFreeSpaceThresholdPercent` | `GUARDIAN_NODE_FREE_SPACE_THRESHOLD_PERCENT` | `10` | Node/ProxBox low free space threshold (%) |
| `guardian.slackChannel` | `GUARDIAN_SLACK_CHANNEL` | `#kusanagi-alerts` | Slack channel for warnings & daily forecasts |
| `guardian.backupTool` | `GUARDIAN_BACKUP_TOOL` | `velero` | Backup verifier adapter (`velero` or `restic`) |
| `guardian.backupMaxAgeHours` | `GUARDIAN_BACKUP_MAX_AGE_HOURS` | `24` | Max healthy backup age in hours |
| `guardian.veleroApiUrl` | `GUARDIAN_VELERO_API_URL` | `""` | Velero REST/K8s API base URL |
| `guardian.resticApiUrl` | `GUARDIAN_RESTIC_API_URL` | `""` | Restic REST API base URL (optional) |
| `guardian.resticRepository` | `GUARDIAN_RESTIC_REPOSITORY` | `""` | Restic CLI repository (optional fallback) |
| `guardian.prometheusUrl` | `GUARDIAN_PROMETHEUS_URL` | `""` | Prometheus/OpenObserve PromQL endpoint |
| `guardian.githubRepo` | `GUARDIAN_GITHUB_REPO` | `JZacharie/Amaraki` | Target `owner/repo` for manual review issues |
| `guardian.forecastDays` | `GUARDIAN_FORECAST_DAYS` | `7` | Historical lookback window (days) |
| `guardian.forecastHorizonDays` | `GUARDIAN_FORECAST_HORIZON_DAYS` | `14` | Alert horizon for predicted saturation (days) |
| `guardian.namespaces` | `GUARDIAN_NAMESPACES` | `[]` | Comma-separated include list (empty = all) |
| `guardian.excludeNamespaces` | `GUARDIAN_EXCLUDE_NAMESPACES` | `[]` | Comma-separated exclude list |
| `guardian.dryRun` | `GUARDIAN_DRY_RUN` | `false` | Disable mutations and external dispatches |
| `guardian.runForecast` | `GUARDIAN_RUN_FORECAST` | `true` | Enable linear regression forecasting |

Secrets (injected via `secretKeyRef`, never stored in Git):
- `kusanagi-slack-webhook` (`webhook-url`) → `KUSANAGI_SLACK_WEBHOOK`
- `github-bot-token` (`token`) → `GITHUB_BOT_TOKEN`

## Observability

### Prometheus Metrics (`/metrics`)
- `guardian_runs_total`
- `guardian_pvc_checked_total`
- `guardian_pvc_disabled_total`
- `guardian_db_alerts_total`
- `guardian_backup_missing_total`
- `guardian_node_disk_alerts_total`
- `guardian_issues_created_total`
- `guardian_alerts_sent_total`
- `guardian_forecasts_generated_total`
- `guardian_last_run_timestamp_seconds`

### Structured Audit Logs
Every action, alert, and issue creation emits a structured JSON log event with `event="disk_guardian_audit"`, `action`, `resource_type`, `resource_id`, `severity`, `reason`, and `outcome`.
