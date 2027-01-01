---
name: sre-cluster-stability-audit
description: Daily SRE stability audit for the jo3 Kubernetes cluster via OpenObserve (PromQL metrics, k8s_events, workload/database/ingress logs) and live Kubernetes state (nodes, CSINodes, live Warning events). Correlates root causes with jo3 GitOps manifests, deduplicates against open GitHub issues, and opens prioritized wave-labeled issues in JZacharie/jo3. Compatible with antigravity and opencode-ai.
---

# SRE Cluster Stability Audit (`jo3`)

## Overview

Perform an end-to-end daily SRE health and stability audit of the `jo3` cluster, combining:
1. **OpenObserve Metrics (PromQL)** — node health, pod waiting/CrashLoopBackOff, 24h container restarts, OOMKills, node & PVC disk saturation, ArgoCD health/sync, cert-manager readiness.
2. **OpenObserve Logs (SQL)** — 24h and 1h `k8s_events` Warning aggregations, workload error logs (`default`), PostgreSQL (`pg_prd`), and ingress errors (`traefik`).
3. **Live Kubernetes State** — `nodes`, `csinodes` (CSI driver registration), and live Warning events via `kubernetes-mcp` or read-only `kubectl`.
4. **GitOps Correlation & Deduplication** — map each root cause to exact files in `~/workspace/jo3` (`Applications/`, `values/`, `manifests/`), deduplicate against `gh issue list --repo JZacharie/jo3 --state open` and `~/workspace/wiki/agents/agent-sre-cluster-auditor/memory.md`.
5. **Actionable Issue Creation** — create concise, prioritized, wave-labeled GitHub issues in `JZacharie/jo3` and archive a daily report in `wiki`.

**Strict safety & token rules:**
- **Read-only on cluster & OpenObserve**: never run destructive SQL (`DROP`, `TRUNCATE`) or mutating `kubectl` commands (`apply`, `delete`, `patch`, `drain`).
- **Never dump raw logs**: always aggregate (`GROUP BY ... ORDER BY cnt DESC LIMIT 40`) or sample targeted namespaces (`LIMIT 15-20`) with `agent_options: { output_format: "csv", mode: "partition" }`.
- **Never leak secrets**: redact tokens, passwords, and credentials from any log snippet before writing to GitHub or `wiki`.

---

## Step 1 — Baseline Open Issues & Memory

Before querying telemetry, load existing context to prevent duplicates:
1. Read `~/workspace/wiki/agents/agent-sre-cluster-auditor/memory.md` (if present).
2. List open issues in `JZacharie/jo3`:
   ```bash
   gh issue list --repo JZacharie/jo3 --state open --limit 60 --json number,title,labels,url
   ```

---

## Step 2 — Cluster Metrics Audit (OpenObserve `PrometheusRangeQuery`)

Run these PromQL queries over a short recent window (last 10 min, `step: "5m"`):

1. **Nodes NotReady**:
   ```promql
   kube_node_status_condition{condition="Ready",status="true"} == 0
   ```
2. **Waiting / CrashLoopBackOff containers**:
   ```promql
   topk(30, max by (namespace, pod, container, reason) (kube_pod_container_status_waiting_reason == 1))
   ```
3. **High container restart churn (last 24h)**:
   ```promql
   topk(25, sum by (namespace, pod, container) (increase(kube_pod_container_status_restarts_total[24h])) > 5)
   ```
4. **OOMKilled containers**:
   ```promql
   max by (namespace, pod, container) (kube_pod_container_status_last_terminated_reason{reason="OOMKilled"} == 1)
   ```
5. **Failed / Pending pods**:
   ```promql
   max by (namespace, pod, phase) (kube_pod_status_phase{phase=~"Pending|Failed|Unknown"} == 1)
   ```
6. **Node root/data filesystem usage (%)**:
   ```promql
   topk(15, max by (instance, mountpoint, device) ((1 - (node_filesystem_avail_bytes{fstype!~"tmpfs|overlay|squashfs|nsfs"} / node_filesystem_size_bytes{fstype!~"tmpfs|overlay|squashfs|nsfs"})) * 100))
   ```
7. **PVC usage (%)**:
   ```promql
   topk(15, max by (namespace, persistentvolumeclaim) ((kubelet_volume_stats_used_bytes / kubelet_volume_stats_capacity_bytes) * 100))
   ```
8. **ArgoCD degraded or OutOfSync apps**:
   ```promql
   argocd_app_info{health_status!="Healthy"}
   argocd_app_info{sync_status!="Synced"}
   ```
9. **Cert-Manager non-ready certificates**:
   ```promql
   certmanager_certificate_ready_status{condition="False"} == 1
   ```
   *(Also note duplicate metric ingestion if `argocd_app_info` appears multiple times per app across Prometheus/OTel collectors.)*

---

## Step 3 — Kubernetes Events & Workload Logs (OpenObserve `SearchSQL`)

Use `agent_options: { output_format: "csv", mode: "partition" }` over the last 24h (and last 1h for active issues):

1. **Global Warning reasons (`k8s_events`, 24h)**:
   ```sql
   SELECT body_object_reason, COUNT(*) AS cnt, COUNT(DISTINCT k8s_namespace_name) AS ns_cnt, MAX(body_object_note) AS sample_note
   FROM "k8s_events"
   WHERE body_object_type = 'Warning'
   GROUP BY body_object_reason
   ORDER BY cnt DESC
   LIMIT 50
   ```
2. **High-impact stability events (`k8s_events`, 24h)**:
   ```sql
   SELECT k8s_namespace_name, body_object_reason, COUNT(*) AS cnt, MAX(body_object_note) AS sample_note
   FROM "k8s_events"
   WHERE body_object_type = 'Warning'
     AND body_object_reason IN (
       'BackOff', 'OOMKilling', 'Evicted', 'FailedCreatePodSandBox',
       'FailedScheduling', 'FailedMount', 'FailedAttachVolume',
       'FailedSync', 'FailedCreate', 'NodeNotReady', 'FreeDiskSpaceFailed',
       'ImageGCFailed', 'SystemOOM', 'FailedUpdateStatus', 'KEDAScalerFailed'
     )
   GROUP BY k8s_namespace_name, body_object_reason
   ORDER BY cnt DESC
   LIMIT 50
   ```
3. **Top `Unhealthy` probe failures (`k8s_events`, 24h)**:
   ```sql
   SELECT k8s_namespace_name, body_object_reportingcontroller, COUNT(*) AS cnt, MAX(body_object_note) AS sample_note
   FROM "k8s_events"
   WHERE body_object_type = 'Warning' AND body_object_reason = 'Unhealthy'
   GROUP BY k8s_namespace_name, body_object_reportingcontroller
   ORDER BY cnt DESC
   LIMIT 30
   ```
4. **Targeted root-cause log sampling (`default`, `pg_prd`, `traefik`)**:
   - Query `pg_prd` for `fatal|error|oom|killed|switchover` (`LIMIT 20`).
   - Query `traefik` for non-empty `error` grouped by `(ingress, servicename, error)` (`LIMIT 20`).
   - Query `default` ONLY for the specific namespaces flagged in Steps 2–3 (`LIMIT 15` per group) to extract the exact error message (e.g., `exec format error`, migration SQL error, `EPERM`, SHA1 GPG error, `NOT_SERVING`).

---

## Step 4 — Live Kubernetes Verification (`kubernetes-mcp` / `kubectl`)

Check live cluster invariants (read-only):
- **Nodes status & versions**: verify all nodes are `Ready`.
- **CSINodes registration**: verify `csi.proxmox.sinextra.dev` is registered on every Proxmox worker node (`vm161`–`vm169`).
- **Live Warning events**: inspect the most recent Warning events to separate active ongoing incidents from resolved transient spikes.

---

## Step 5 — Causal Grouping, Wave Prioritization & Issue Creation

Group symptoms by **root cause** (never open 10 separate issues for one underlying node/control-plane failure):

| Wave | Priority | Scope |
|---|---|---|
| `wave-1` | `priority/P0` | Control-plane / etcd timeouts, control-plane disk >85%, `kube-system` evictions, `metrics-server`, CSI driver missing, production DB (`pg-prd`) OOMKill/failover |
| `wave-2` | `priority/P1` | Storage provisioners (`nfs-client`), Kyverno fail-closed webhook 502/timeouts, observability pipeline (`openobserve-collector`), worker/NFS capacity >80% |
| `wave-3` | `priority/P1` / `priority/P2` | Broken app migrations / ArgoCD `OutOfSync`/`Degraded`, KEDA/Knative scaling, Kyverno `PolicyViolation` storms, `cert-manager` `Ready=False` |
| `wave-4` | `priority/P2` | Maintenance CronJobs, internal workflows, high-restart app churn, operator probe tuning, Ingress TLS `BadConfig` |

### Issue Creation Rules
- **Cap**: create at most **5 new issues per daily run** (highest priority first) to avoid backlog flooding.
- **Deduplication**: if an open issue already covers the same root cause, do **not** create a duplicate; optionally add a concise comment if significant new evidence appeared (e.g., newly impacted namespaces).
- **Required format** (`gh issue create --repo JZacharie/jo3`):
  - Conventional title: `fix(<scope>): <concise French summary>` or `infra(<scope>): <concise French summary>`.
  - Labels (all verified in `JZacharie/jo3`): `priority/P<0|1|2>`, `type/<bug|infra|security>`, `status/ready`, `area: technique`, `vision: k8s-app`, `wave-<1|2|3|4>`.
  - Body sections: `## Contexte SRE`, `### Preuves observées` (metrics + event counts + anonymized log excerpts), `### Cause racine & Fichiers concernés` (paths in `jo3`), `## Plan d'action proposé`, `## Critères d'acceptation` (checkboxes), and orchestration tag:
    `<!-- AMARAKI_PLAN: time=~45m | tokens=~350k | available=true | capacity=OK -->`

---

## Step 6 — Memory Update, Report Archiving & Slack Summary

1. Update `~/workspace/wiki/agents/agent-sre-cluster-auditor/memory.md` with date, detected root causes, created/referenced issue URLs, and ignored transient items.
2. Archive the daily audit summary in `~/workspace/wiki/reports/sre/YYYY-MM-DD-jo3-sre-audit.md` and commit/push to `wiki`.
3. Post a concise French SRE digest on `#ai` (cluster stability score/status, top active P0/P1 risks, links to created issues, and next recommended wave).
