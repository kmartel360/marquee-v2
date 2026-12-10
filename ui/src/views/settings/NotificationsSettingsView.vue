<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue';
import { CheckCircle2, FlaskConical, Loader2, Pencil, Plus, Trash2 } from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import {
  createNotificationChannel,
  deleteNotificationChannel,
  listNotificationChannels,
  testNotificationChannel,
  updateNotificationChannel,
  type NotificationChannelResponse,
  type NotificationChannelType,
} from '@/api/integrations';
import { ApiClientError } from '@/lib/api';

const loading = ref(true);
const error = ref('');
const feedback = ref('');
const channels = ref<NotificationChannelResponse[]>([]);
const testingId = ref<string | null>(null);

const modalOpen = ref(false);
const editId = ref<string | null>(null);
const saving = ref(false);
const form = reactive({
  name: '',
  channel_type: 'discord' as NotificationChannelType,
  url: '',
  chat_id: '',
  username: '',
  webhook_url: '',
  token: '',
  user_key: '',
  signing_secret: '',
  enabled: true,
  on_grab: true,
  on_import: true,
  on_upgrade: true,
  on_rename: false,
  on_delete: false,
  on_download_failed: true,
  on_health_issue: true,
});

const deleteTarget = ref<NotificationChannelResponse | null>(null);
const deleting = ref(false);

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    channels.value = await listNotificationChannels();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load notification channels.';
  } finally {
    loading.value = false;
  }
}

function openCreate(): void {
  editId.value = null;
  form.name = '';
  form.channel_type = 'discord';
  form.url = '';
  form.chat_id = '';
  form.username = '';
  form.webhook_url = '';
  form.token = '';
  form.user_key = '';
  form.signing_secret = '';
  form.enabled = true;
  form.on_grab = true;
  form.on_import = true;
  form.on_upgrade = true;
  form.on_rename = false;
  form.on_delete = false;
  form.on_download_failed = true;
  form.on_health_issue = true;
  modalOpen.value = true;
}

function openEdit(c: NotificationChannelResponse): void {
  editId.value = String(c.id);
  form.name = c.name;
  form.channel_type = c.channel_type;
  form.url = c.config?.url ?? '';
  form.chat_id = c.config?.chat_id ?? '';
  form.username = c.config?.username ?? '';
  form.webhook_url = '';
  form.token = '';
  form.user_key = '';
  form.signing_secret = '';
  form.enabled = c.enabled;
  form.on_grab = c.on_grab;
  form.on_import = c.on_import;
  form.on_upgrade = c.on_upgrade;
  form.on_rename = c.on_rename;
  form.on_delete = c.on_delete;
  form.on_download_failed = c.on_download_failed;
  form.on_health_issue = c.on_health_issue;
  modalOpen.value = true;
}

async function save(): Promise<void> {
  if (!form.name.trim()) return;
  saving.value = true;
  error.value = '';
  const hasAnySecret =
    form.webhook_url.trim() || form.token.trim() || form.user_key.trim() || form.signing_secret.trim();
  const body = {
    name: form.name.trim(),
    channel_type: form.channel_type,
    enabled: form.enabled,
    config: {
      url: form.url.trim() || null,
      chat_id: form.chat_id.trim() || null,
      username: form.username.trim() || null,
    },
    secrets: hasAnySecret
      ? {
          webhook_url: form.webhook_url.trim() || null,
          token: form.token.trim() || null,
          user_key: form.user_key.trim() || null,
          signing_secret: form.signing_secret.trim() || null,
        }
      : null,
    on_grab: form.on_grab,
    on_import: form.on_import,
    on_upgrade: form.on_upgrade,
    on_rename: form.on_rename,
    on_delete: form.on_delete,
    on_download_failed: form.on_download_failed,
    on_health_issue: form.on_health_issue,
  };
  try {
    if (editId.value) await updateNotificationChannel(editId.value, body);
    else await createNotificationChannel(body);
    modalOpen.value = false;
    await load();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save notification channel.';
  } finally {
    saving.value = false;
  }
}

async function handleTest(c: NotificationChannelResponse): Promise<void> {
  testingId.value = String(c.id);
  error.value = '';
  feedback.value = '';
  try {
    await testNotificationChannel(String(c.id));
    feedback.value = `Test notification sent via "${c.name}".`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : `Test failed for "${c.name}".`;
  } finally {
    testingId.value = null;
  }
}

async function confirmDelete(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  try {
    await deleteNotificationChannel(String(deleteTarget.value.id));
    deleteTarget.value = null;
    await load();
  } finally {
    deleting.value = false;
  }
}

onMounted(() => void load());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <p class="text-sm text-muted">
        Send alerts to Discord, ntfy, Gotify, Pushover, Telegram, or custom HTTP webhooks on acquisition and health events.
      </p>
      <button type="button" class="btn btn-primary shrink-0" @click="openCreate">
        <Plus class="h-3.5 w-3.5" />
        <span>Add Channel</span>
      </button>
    </div>

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading channels…</div>
    <div
      v-else-if="channels.length === 0"
      class="border border-dashed border-border rounded-ui py-10 text-center text-sm text-muted"
    >
      No notification channels configured.
    </div>
    <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
      <div
        v-for="c in channels"
        :key="String(c.id)"
        class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0"
      >
        <div class="min-w-0 space-y-0.5">
          <div class="flex items-center gap-2">
            <span class="text-sm font-semibold text-fg">{{ c.name }}</span>
            <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-obi text-muted rounded-chip">
              {{ c.channel_type }}
            </span>
          </div>
          <div v-if="c.last_error" class="font-mono text-[11px] text-err break-words">{{ c.last_error }}</div>
        </div>
        <div class="flex items-center gap-1.5 shrink-0">
          <button type="button" class="btn btn-sm" :disabled="testingId === String(c.id)" @click="handleTest(c)">
            <Loader2 v-if="testingId === String(c.id)" class="h-3.5 w-3.5 animate-spin" />
            <FlaskConical v-else class="h-3.5 w-3.5" />
            <span>Test</span>
          </button>
          <button type="button" class="btn btn-sm" @click="openEdit(c)">
            <Pencil class="h-3.5 w-3.5" />
          </button>
          <button type="button" class="btn btn-sm text-err" @click="deleteTarget = c">
            <Trash2 class="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    </div>

    <ArchitecturalModal
      :open="modalOpen"
      :title="editId ? 'Edit Notification Channel' : 'Add Notification Channel'"
      size="md"
      :busy="saving"
      @close="modalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="save">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Name</span>
            <input v-model="form.name" type="text" class="field text-base sm:text-sm" required />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Provider</span>
            <select v-model="form.channel_type" class="field text-base sm:text-sm">
              <option value="discord">Discord</option>
              <option value="ntfy">ntfy</option>
              <option value="gotify">Gotify</option>
              <option value="pushover">Pushover</option>
              <option value="telegram">Telegram</option>
              <option value="webhook">Custom Webhook</option>
            </select>
          </label>
        </div>

        <label v-if="form.channel_type === 'discord'" class="block space-y-1">
          <span class="micro-label">Discord Webhook URL {{ editId ? '(leave blank to keep)' : '' }}</span>
          <input v-model="form.webhook_url" type="password" class="field font-mono text-base sm:text-sm" autocomplete="off" />
        </label>

        <label
          v-if="form.channel_type === 'ntfy' || form.channel_type === 'gotify' || form.channel_type === 'webhook'"
          class="block space-y-1"
        >
          <span class="micro-label">Endpoint URL</span>
          <input v-model="form.url" type="url" class="field font-mono text-base sm:text-sm" placeholder="https://ntfy.sh/my-topic" />
        </label>

        <label
          v-if="form.channel_type === 'ntfy' || form.channel_type === 'gotify' || form.channel_type === 'pushover' || form.channel_type === 'telegram'"
          class="block space-y-1"
        >
          <span class="micro-label">Token / API Key {{ editId ? '(leave blank to keep)' : '' }}</span>
          <input v-model="form.token" type="password" class="field font-mono text-base sm:text-sm" autocomplete="off" />
        </label>

        <label v-if="form.channel_type === 'pushover'" class="block space-y-1">
          <span class="micro-label">User Key</span>
          <input v-model="form.user_key" type="password" class="field font-mono text-base sm:text-sm" autocomplete="off" />
        </label>

        <label v-if="form.channel_type === 'telegram'" class="block space-y-1">
          <span class="micro-label">Chat ID</span>
          <input v-model="form.chat_id" type="text" class="field font-mono text-base sm:text-sm" />
        </label>

        <label v-if="form.channel_type === 'webhook'" class="block space-y-1">
          <span class="micro-label">HMAC Signing Secret (optional)</span>
          <input v-model="form.signing_secret" type="password" class="field font-mono text-base sm:text-sm" autocomplete="off" />
        </label>

        <div class="grid grid-cols-2 gap-2 pt-1">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enabled</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.on_grab" type="checkbox" class="accent-[var(--accent)]" />
            <span>On Grab</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.on_import" type="checkbox" class="accent-[var(--accent)]" />
            <span>On Import</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.on_upgrade" type="checkbox" class="accent-[var(--accent)]" />
            <span>On Upgrade</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.on_download_failed" type="checkbox" class="accent-[var(--accent)]" />
            <span>On Download Failed</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.on_health_issue" type="checkbox" class="accent-[var(--accent)]" />
            <span>On Health Issue</span>
          </label>
        </div>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="modalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="saving" @click="save">Save</button>
      </template>
    </ArchitecturalModal>

    <ConfirmModal
      :open="Boolean(deleteTarget)"
      title="Delete Notification Channel"
      :message="deleteTarget ? `Delete '${deleteTarget.name}'?` : null"
      confirm-label="Delete"
      danger
      :busy="deleting"
      @close="deleteTarget = null"
      @confirm="confirmDelete"
    />
  </div>
</template>
