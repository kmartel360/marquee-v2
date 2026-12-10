<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  Loader2,
  Play,
  RefreshCw,
  RotateCcw,
  Trash2,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  createBackup,
  deleteBackup,
  getDiagnostics,
  getDiskSpace,
  getSystemHealth,
  getSystemStatus,
  listBackups,
  listLogFiles,
  listSchedules,
  restoreBackup,
  runSchedule,
  tailLogs,
  type BackupEntryResponse,
  type DiskSpaceResponse,
  type HealthCheckResponse,
  type JobScheduleResponse,
  type LogFileResponse,
  type SystemDiagnosticsResponse,
  type SystemStatusResponse,
} from '@/api/system';
import { ApiClientError } from '@/lib/api';
import { formatBytes, formatDateTime, formatDuration, formatRelative } from '@/lib/format';

const activeTab = ref<'status' | 'tasks' | 'backups' | 'logs'>('status');
const loading = ref(true);
const error = ref('');
const feedback = ref('');

const status = ref<SystemStatusResponse | null>(null);
const diagnostics = ref<SystemDiagnosticsResponse | null>(null);
const healthChecks = ref<HealthCheckResponse[]>([]);
const diskSpaces = ref<DiskSpaceResponse[]>([]);
const schedules = ref<JobScheduleResponse[]>([]);
const backups = ref<BackupEntryResponse[]>([]);
const logFiles = ref<LogFileResponse[]>([]);
const selectedLogFile = ref('');
const logLines = ref<string[]>([]);

const busyKey = ref<string | null>(null);
const confirmAction = ref<{ kind: 'restore' | 'delete'; filename: string } | null>(null);

const tabs = computed(() => [
  { id: 'status', label: 'Status & Health', count: healthChecks.value.length || undefined },
  { id: 'tasks', label: 'Scheduled Tasks', count: schedules.value.length },
  { id: 'backups', label: 'Backups', count: backups.value.length },
  { id: 'logs', label: 'Logs', count: logFiles.value.length },
]);

async function loadTab(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    if (activeTab.value === 'status') {
      const [st, diag, hc, ds] = await Promise.all([
        getSystemStatus(),
        getDiagnostics(),
        getSystemHealth(),
        getDiskSpace(),
      ]);
      status.value = st;
      diagnostics.value = diag;
      healthChecks.value = hc;
      diskSpaces.value = ds;
    } else if (activeTab.value === 'tasks') {
      schedules.value = await listSchedules();
    } else if (activeTab.value === 'backups') {
      backups.value = await listBackups();
    } else {
      logFiles.value = await listLogFiles();
      if (!selectedLogFile.value && logFiles.value[0]) {
        selectedLogFile.value = logFiles.value[0].filename;
      }
      if (selectedLogFile.value) {
        const res = await tailLogs({ file: selectedLogFile.value, lines: 200 });
        logLines.value = res.lines;
      }
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load system info.';
  } finally {
    loading.value = false;
  }
}

async function handleRunTask(taskKey: string): Promise<void> {
  busyKey.value = taskKey;
  feedback.value = '';
  try {
    const res = await runSchedule(taskKey);
    feedback.value = `Task "${taskKey}" queued (job #${res.job_id}).`;
  } finally {
    busyKey.value = null;
  }
}

async function handleCreateBackup(): Promise<void> {
  busyKey.value = 'backup';
  feedback.value = '';
  try {
    const res = await createBackup();
    feedback.value = `Backup queued (job #${res.job_id}).`;
    await loadTab();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Backup failed.';
  } finally {
    busyKey.value = null;
  }
}

async function executeBackupAction(): Promise<void> {
  if (!confirmAction.value) return;
  const { kind, filename } = confirmAction.value;
  busyKey.value = filename;
  try {
    if (kind === 'restore') {
      await restoreBackup(filename);
      feedback.value = `Restored backup "${filename}". Restart Marquee if needed.`;
    } else {
      await deleteBackup(filename);
      feedback.value = `Deleted backup "${filename}".`;
    }
    confirmAction.value = null;
    await loadTab();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Backup operation failed.';
  } finally {
    busyKey.value = null;
  }
}

async function loadLogTail(): Promise<void> {
  if (!selectedLogFile.value) return;
  const res = await tailLogs({ file: selectedLogFile.value, lines: 200 });
  logLines.value = res.lines;
}

watch(activeTab, () => void loadTab());
watch(selectedLogFile, () => {
  if (activeTab.value === 'logs') void loadLogTail();
});
onMounted(() => void loadTab());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Inspect runtime health, storage volumes, background schedules, encrypted backups, and bounded log tails.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="System sections" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading system data…</div>

    <!-- Tab 1: Status & Health -->
    <section v-else-if="activeTab === 'status'" class="space-y-4">
      <div v-if="status" class="grid grid-cols-2 sm:grid-cols-4 gap-3">
        <div class="border border-border bg-card rounded-ui p-3 space-y-1">
          <div class="micro-label">VERSION</div>
          <div class="font-mono text-sm font-semibold text-fg">{{ status.version }}</div>
        </div>
        <div class="border border-border bg-card rounded-ui p-3 space-y-1">
          <div class="micro-label">DATABASE</div>
          <div class="font-mono text-sm font-semibold uppercase text-fg">{{ status.database_backend }}</div>
        </div>
        <div class="border border-border bg-card rounded-ui p-3 space-y-1">
          <div class="micro-label">UPTIME</div>
          <div class="font-mono text-sm font-semibold tabular-nums text-fg">{{ formatDuration(status.uptime_seconds) }}</div>
        </div>
        <div class="border border-border bg-card rounded-ui p-3 space-y-1">
          <div class="micro-label">FFPROBE</div>
          <div class="font-mono text-sm font-semibold" :class="status.ffprobe_available ? 'text-ok' : 'text-warn'">
            {{ status.ffprobe_available ? 'Available' : 'Missing' }}
          </div>
        </div>
      </div>

      <!-- Health Checks -->
      <div class="border border-border bg-card rounded-ui overflow-hidden">
        <header class="border-b border-border bg-obi px-4 py-2">
          <span class="micro-label">HEALTH CHECKS</span>
        </header>
        <div v-if="healthChecks.length === 0" class="p-4 text-xs font-mono text-ok flex items-center gap-2">
          <CheckCircle2 class="h-4 w-4" />
          <span>No health issues detected.</span>
        </div>
        <ul v-else class="divide-y divide-border">
          <li
            v-for="(h, i) in healthChecks"
            :key="i"
            class="px-4 py-2.5 flex items-start gap-2 text-xs"
          >
            <AlertTriangle
              class="h-4 w-4 shrink-0 mt-0.5"
              :class="h.severity === 'error' ? 'text-err' : 'text-warn'"
            />
            <div class="min-w-0">
              <div class="font-mono text-[11px] text-muted">{{ h.source }}</div>
              <div class="text-fg break-words">{{ h.message }}</div>
            </div>
          </li>
        </ul>
      </div>

      <!-- Disk Space -->
      <div v-if="diskSpaces.length" class="border border-border bg-card rounded-ui overflow-hidden">
        <header class="border-b border-border bg-obi px-4 py-2">
          <span class="micro-label">DISK SPACE</span>
        </header>
        <div class="p-4 space-y-3">
          <div v-for="d in diskSpaces" :key="d.path" class="space-y-1 font-mono text-xs">
            <div class="flex items-center justify-between gap-2">
              <span class="text-fg break-all">{{ d.label || d.path }}</span>
              <span class="text-muted tabular-nums shrink-0">
                {{ formatBytes(d.free_bytes) }} free / {{ formatBytes(d.total_bytes) }}
              </span>
            </div>
            <div class="h-1.5 w-full bg-chip rounded-[1px] overflow-hidden">
              <div
                class="h-full bg-accent"
                :style="{ width: `${d.total_bytes > 0 ? Math.min(100, Math.round((d.used_bytes / d.total_bytes) * 100)) : 0}%` }"
              />
            </div>
          </div>
        </div>
      </div>

      <!-- Diagnostics Counts -->
      <div v-if="diagnostics" class="border border-border bg-card rounded-ui p-4 font-mono text-xs text-muted flex flex-wrap gap-x-5 gap-y-1.5 tabular-nums">
        <span>Items: <strong class="text-fg">{{ diagnostics.media_items }}</strong></span>
        <span>Targets: <strong class="text-fg">{{ diagnostics.version_targets }}</strong></span>
        <span>Files: <strong class="text-fg">{{ diagnostics.media_files }}</strong></span>
        <span>Sessions: <strong class="text-fg">{{ diagnostics.active_sessions }}</strong></span>
        <span>Jobs Queued: <strong class="text-fg">{{ diagnostics.jobs_queued }}</strong></span>
        <span>Jobs Running: <strong class="text-fg">{{ diagnostics.jobs_running }}</strong></span>
      </div>
    </section>

    <!-- Tab 2: Scheduled Tasks -->
    <section v-else-if="activeTab === 'tasks'" class="divide-y divide-border border border-border rounded-ui bg-card">
      <div
        v-for="task in schedules"
        :key="task.task_key"
        class="p-3.5 flex items-center justify-between gap-2 text-xs min-w-0"
      >
        <div class="min-w-0 space-y-0.5">
          <div class="font-mono font-semibold text-fg truncate">{{ task.task_key }}</div>
          <div class="font-mono text-[11px] text-muted tabular-nums">
            Every {{ formatDuration(task.interval_secs) }}
            <template v-if="task.last_run_at"> · Last {{ formatRelative(task.last_run_at) }}</template>
            <template v-if="task.last_status"> ({{ task.last_status }})</template>
          </div>
        </div>
        <button
          type="button"
          class="btn btn-sm shrink-0"
          :disabled="busyKey === task.task_key"
          @click="handleRunTask(task.task_key)"
        >
          <Loader2 v-if="busyKey === task.task_key" class="h-3.5 w-3.5 animate-spin" />
          <Play v-else class="h-3.5 w-3.5" />
          <span>Run Now</span>
        </button>
      </div>
    </section>

    <!-- Tab 3: Backups -->
    <section v-else-if="activeTab === 'backups'" class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary" :disabled="busyKey === 'backup'" @click="handleCreateBackup">
          <Archive class="h-3.5 w-3.5" />
          <span>Create Backup</span>
        </button>
      </div>
      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-if="backups.length === 0" class="py-10 text-center text-xs font-mono text-muted">
          No backups created yet.
        </div>
        <div
          v-for="b in backups"
          :key="b.filename"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 text-xs min-w-0"
        >
          <div class="min-w-0 space-y-0.5 font-mono">
            <div class="text-fg break-all">{{ b.filename }}</div>
            <div class="text-[11px] text-muted tabular-nums">
              {{ formatBytes(b.size_bytes) }} · {{ formatDateTime(b.created_at) }}
            </div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="confirmAction = { kind: 'restore', filename: b.filename }">
              <RotateCcw class="h-3.5 w-3.5" />
              <span>Restore</span>
            </button>
            <button type="button" class="btn btn-sm text-err" @click="confirmAction = { kind: 'delete', filename: b.filename }">
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Tab 4: Logs -->
    <section v-else class="space-y-3">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <select v-model="selectedLogFile" class="field w-auto font-mono text-base sm:text-sm" aria-label="Log file">
          <option v-for="lf in logFiles" :key="lf.filename" :value="lf.filename">
            {{ lf.filename }} ({{ formatBytes(lf.size_bytes) }})
          </option>
        </select>
        <button type="button" class="btn btn-sm" @click="loadLogTail">
          <RefreshCw class="h-3.5 w-3.5" />
          <span>Refresh Tail</span>
        </button>
      </div>

      <pre
        class="border border-border bg-bg rounded-ui p-3.5 font-mono text-[11px] text-fg overflow-x-auto max-h-[55dvh] leading-relaxed"
      >{{ logLines.length ? logLines.join('\n') : 'No log lines available.' }}</pre>
    </section>

    <ConfirmModal
      :open="Boolean(confirmAction)"
      :title="confirmAction?.kind === 'restore' ? 'Restore Backup' : 'Delete Backup'"
      :message="
        confirmAction
          ? confirmAction.kind === 'restore'
            ? `Restore '${confirmAction.filename}'? This will replace the current database.`
            : `Delete backup '${confirmAction.filename}'?`
          : null
      "
      :confirm-label="confirmAction?.kind === 'restore' ? 'Restore' : 'Delete'"
      danger
      :busy="Boolean(busyKey)"
      @close="confirmAction = null"
      @confirm="executeBackupAction"
    />
  </div>
</template>
