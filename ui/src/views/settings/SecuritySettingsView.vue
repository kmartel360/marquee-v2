<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { Check, Copy, KeyRound, Plus, Trash2 } from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  createApiKey,
  deleteApiKey,
  listApiKeys,
  listAuditLogs,
  listSessions,
  revokeSession,
  type ApiKeyResponse,
  type AuditLogResponse,
  type SessionResponse,
} from '@/api/security';
import { ApiClientError } from '@/lib/api';
import { formatDateTime, formatRelative } from '@/lib/format';

const activeTab = ref<'keys' | 'sessions' | 'audit'>('keys');
const loading = ref(true);
const error = ref('');

const apiKeys = ref<ApiKeyResponse[]>([]);
const sessions = ref<SessionResponse[]>([]);
const auditLogs = ref<AuditLogResponse[]>([]);

const newKeyName = ref('');
const creatingKey = ref(false);
const revealedKey = ref<string | null>(null);
const copiedKey = ref(false);

const deleteTarget = ref<{ kind: 'key' | 'session'; id: string; label: string } | null>(null);
const deleting = ref(false);

const tabs = computed(() => [
  { id: 'keys', label: 'API Keys', count: apiKeys.value.length },
  { id: 'sessions', label: 'Active Sessions', count: sessions.value.length },
  { id: 'audit', label: 'Audit Log', count: auditLogs.value.length },
]);

async function loadTab(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    if (activeTab.value === 'keys') {
      apiKeys.value = await listApiKeys();
    } else if (activeTab.value === 'sessions') {
      sessions.value = await listSessions();
    } else {
      const page = await listAuditLogs({ page: 1, page_size: 50 });
      auditLogs.value = page.items;
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load security data.';
  } finally {
    loading.value = false;
  }
}

async function handleCreateKey(): Promise<void> {
  if (!newKeyName.value.trim()) return;
  creatingKey.value = true;
  error.value = '';
  try {
    const res = await createApiKey({ name: newKeyName.value.trim() });
    revealedKey.value = res.raw_key;
    newKeyName.value = '';
    await loadTab();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to create API key.';
  } finally {
    creatingKey.value = false;
  }
}

async function copyRevealed(): Promise<void> {
  if (!revealedKey.value) return;
  try {
    await navigator.clipboard.writeText(revealedKey.value);
    copiedKey.value = true;
    setTimeout(() => (copiedKey.value = false), 2000);
  } catch {
    // Ignore clipboard error
  }
}

async function confirmDelete(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  try {
    if (deleteTarget.value.kind === 'key') await deleteApiKey(deleteTarget.value.id);
    else await revokeSession(deleteTarget.value.id);
    deleteTarget.value = null;
    await loadTab();
  } finally {
    deleting.value = false;
  }
}

watch(activeTab, () => void loadTab());
onMounted(() => void loadTab());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Create scoped API keys for *arr clients and automation, review active user sessions, and inspect the security audit log.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Security sections" />

    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <!-- Tab 1: API Keys -->
    <section v-if="activeTab === 'keys'" class="space-y-4">
      <div
        v-if="revealedKey"
        class="border border-ok/40 bg-ok-soft text-ok p-4 rounded-ui space-y-2"
      >
        <div class="text-xs font-semibold">API Key Created — Copy now (shown once only)</div>
        <div class="flex flex-col sm:flex-row sm:items-center gap-2">
          <code class="font-mono text-xs bg-bg text-fg px-2.5 py-1.5 border border-border rounded-ui break-all flex-1">
            {{ revealedKey }}
          </code>
          <button type="button" class="btn btn-sm shrink-0" @click="copyRevealed">
            <Check v-if="copiedKey" class="h-3.5 w-3.5 text-ok" />
            <Copy v-else class="h-3.5 w-3.5" />
            <span>{{ copiedKey ? 'Copied' : 'Copy' }}</span>
          </button>
        </div>
      </div>

      <form class="flex flex-col sm:flex-row gap-2 max-w-lg" @submit.prevent="handleCreateKey">
        <input
          v-model="newKeyName"
          type="text"
          class="field text-base sm:text-sm flex-1"
          placeholder="Key name (e.g. Jellyseerr, Homepage)"
          required
        />
        <button type="submit" class="btn btn-primary shrink-0" :disabled="creatingKey">
          <Plus class="h-3.5 w-3.5" />
          <span>Generate API Key</span>
        </button>
      </form>

      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-if="!loading && apiKeys.length === 0" class="py-10 text-center text-xs font-mono text-muted">
          No API keys created yet.
        </div>
        <div
          v-for="k in apiKeys"
          :key="String(k.id)"
          class="p-3.5 flex items-center justify-between gap-2 min-w-0"
        >
          <div class="min-w-0 space-y-0.5">
            <div class="flex items-center gap-2">
              <KeyRound class="h-3.5 w-3.5 text-accent shrink-0" />
              <span class="text-sm font-semibold text-fg truncate">{{ k.name }}</span>
              <span class="font-mono text-xs text-muted">{{ k.key_prefix }}…</span>
            </div>
            <div class="font-mono text-[11px] text-muted">
              Created {{ formatDateTime(k.created_at) }}
              <template v-if="k.last_used_at"> · Last used {{ formatRelative(k.last_used_at) }}</template>
            </div>
          </div>
          <button
            type="button"
            class="btn btn-sm text-err shrink-0"
            @click="deleteTarget = { kind: 'key', id: String(k.id), label: k.name }"
          >
            <Trash2 class="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    </section>

    <!-- Tab 2: Active Sessions -->
    <section v-else-if="activeTab === 'sessions'" class="divide-y divide-border border border-border rounded-ui bg-card">
      <div v-if="!loading && sessions.length === 0" class="py-10 text-center text-xs font-mono text-muted">
        No active sessions found.
      </div>
      <div
        v-for="s in sessions"
        :key="s.id"
        class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0"
      >
        <div class="min-w-0 space-y-0.5 font-mono text-xs">
          <div class="text-fg break-all">{{ s.user_agent || 'Browser session' }}</div>
          <div class="text-muted text-[11px]">
            IP {{ s.ip_address || 'unknown' }} · Expires {{ formatDateTime(s.expires_at) }}
          </div>
        </div>
        <button
          type="button"
          class="btn btn-sm text-err shrink-0"
          @click="deleteTarget = { kind: 'session', id: s.id, label: s.ip_address || s.id }"
        >
          Revoke
        </button>
      </div>
    </section>

    <!-- Tab 3: Audit Log -->
    <section v-else class="divide-y divide-border border border-border rounded-ui bg-card">
      <div v-if="!loading && auditLogs.length === 0" class="py-10 text-center text-xs font-mono text-muted">
        No audit events recorded.
      </div>
      <div
        v-for="ev in auditLogs"
        :key="String(ev.id)"
        class="p-3 flex flex-col sm:flex-row sm:items-center justify-between gap-2 text-xs min-w-0"
      >
        <div class="min-w-0 space-y-0.5">
          <div class="flex flex-wrap items-center gap-2">
            <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-obi text-fg rounded-chip">
              {{ ev.event_type }}
            </span>
            <span v-if="ev.provider" class="font-mono text-[11px] text-muted">{{ ev.provider }}</span>
            <span v-if="ev.ip_address" class="font-mono text-[11px] text-subtle">{{ ev.ip_address }}</span>
          </div>
        </div>
        <span class="font-mono text-[11px] tabular-nums text-muted shrink-0">
          {{ formatDateTime(ev.created_at) }}
        </span>
      </div>
    </section>

    <ConfirmModal
      :open="Boolean(deleteTarget)"
      :title="deleteTarget?.kind === 'key' ? 'Revoke API Key' : 'Revoke Session'"
      :message="deleteTarget ? `Revoke '${deleteTarget.label}'?` : null"
      confirm-label="Revoke"
      danger
      :busy="deleting"
      @close="deleteTarget = null"
      @confirm="confirmDelete"
    />
  </div>
</template>
