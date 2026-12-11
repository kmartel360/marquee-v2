<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import { RouterLink } from 'vue-router';
import {
  Check,
  CheckCircle2,
  Copy,
  Eye,
  EyeOff,
  KeyRound,
  Laptop,
  Lock,
  LogOut,
  Palette,
  Plus,
  Trash2,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import { changePassword } from '@/api/auth';
import {
  createApiKey,
  deleteApiKey,
  listApiKeys,
  listSessions,
  revokeOtherSessions,
  revokeSession,
  type ApiKeyResponse,
  type CreatedApiKeyResponse,
  type SessionResponse,
} from '@/api/security';
import { ApiClientError } from '@/lib/api';
import { copyToClipboard } from '@/lib/clipboard';
import { useAuthStore } from '@/stores/auth';

const auth = useAuthStore();

const apiKeys = ref<ApiKeyResponse[]>([]);
const sessions = ref<SessionResponse[]>([]);
const loading = ref(true);
const errorMsg = ref('');

const newKeyName = ref('');
const creatingKey = ref(false);
const createdKey = ref<CreatedApiKeyResponse | null>(null);
const copiedRawKey = ref(false);

const pendingDeleteKey = ref<ApiKeyResponse | null>(null);
const pendingRevokeSession = ref<SessionResponse | null>(null);
const confirmRevokeOthers = ref(false);
const busyAction = ref(false);
const feedbackMsg = ref('');

const pwForm = reactive({
  current: '',
  next: '',
  confirm: '',
  showCurrent: false,
  showNext: false,
});
const savingPassword = ref(false);

const pwMismatch = computed(() => pwForm.confirm.length > 0 && pwForm.next !== pwForm.confirm);
const otherSessionsCount = computed(() => sessions.value.filter((s) => !s.is_current).length);

function formatDate(iso: string | null | undefined): string {
  if (!iso) return 'Never';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString(undefined, {
    year: 'numeric',
    month: 'short',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

async function loadProfileSecurity(): Promise<void> {
  loading.value = true;
  errorMsg.value = '';
  try {
    const [keysRes, sessRes] = await Promise.allSettled([listApiKeys(), listSessions()]);
    if (keysRes.status === 'fulfilled') apiKeys.value = keysRes.value;
    if (sessRes.status === 'fulfilled') sessions.value = sessRes.value;
    if (keysRes.status === 'rejected' && sessRes.status === 'rejected') {
      const err = keysRes.reason;
      errorMsg.value =
        err instanceof ApiClientError ? err.message : 'Unable to load account security details.';
    }
  } finally {
    loading.value = false;
  }
}

async function handleCreateKey(): Promise<void> {
  const name = newKeyName.value.trim();
  if (!name) return;
  creatingKey.value = true;
  errorMsg.value = '';
  try {
    const created = await createApiKey({ name });
    createdKey.value = created;
    copiedRawKey.value = false;
    newKeyName.value = '';
    apiKeys.value = [created.key, ...apiKeys.value];
  } catch (err) {
    errorMsg.value = err instanceof ApiClientError ? err.message : 'Failed to create API key.';
  } finally {
    creatingKey.value = false;
  }
}

async function copyRawKey(): Promise<void> {
  if (!createdKey.value?.raw_key) return;
  const ok = await copyToClipboard(createdKey.value.raw_key);
  if (ok) {
    copiedRawKey.value = true;
    window.setTimeout(() => {
      copiedRawKey.value = false;
    }, 2000);
  }
}

async function confirmDeleteKey(): Promise<void> {
  if (!pendingDeleteKey.value) return;
  busyAction.value = true;
  errorMsg.value = '';
  try {
    const id = String(pendingDeleteKey.value.id);
    await deleteApiKey(id);
    apiKeys.value = apiKeys.value.filter((k) => String(k.id) !== id);
    pendingDeleteKey.value = null;
  } catch (err) {
    errorMsg.value = err instanceof ApiClientError ? err.message : 'Failed to delete API key.';
  } finally {
    busyAction.value = false;
  }
}

async function confirmRevokeSession(): Promise<void> {
  if (!pendingRevokeSession.value) return;
  busyAction.value = true;
  errorMsg.value = '';
  try {
    const id = String(pendingRevokeSession.value.id);
    await revokeSession(id);
    sessions.value = sessions.value.filter((s) => String(s.id) !== id);
    pendingRevokeSession.value = null;
  } catch (err) {
    errorMsg.value = err instanceof ApiClientError ? err.message : 'Failed to revoke session.';
  } finally {
    busyAction.value = false;
  }
}

async function handleChangePassword(): Promise<void> {
  if (!pwForm.next || pwMismatch.value) return;
  savingPassword.value = true;
  errorMsg.value = '';
  feedbackMsg.value = '';
  try {
    await changePassword({
      current_password: pwForm.current || null,
      new_password: pwForm.next,
    });
    pwForm.current = '';
    pwForm.next = '';
    pwForm.confirm = '';
    feedbackMsg.value = 'Password updated. Other active sessions have been signed out.';
    await loadProfileSecurity();
  } catch (err) {
    errorMsg.value = err instanceof ApiClientError ? err.message : 'Failed to update password.';
  } finally {
    savingPassword.value = false;
  }
}

async function handleRevokeOtherSessions(): Promise<void> {
  busyAction.value = true;
  errorMsg.value = '';
  feedbackMsg.value = '';
  try {
    const res = await revokeOtherSessions();
    confirmRevokeOthers.value = false;
    feedbackMsg.value = `Revoked ${res.revoked} other session(s).`;
    await loadProfileSecurity();
  } catch (err) {
    errorMsg.value = err instanceof ApiClientError ? err.message : 'Failed to revoke other sessions.';
  } finally {
    busyAction.value = false;
  }
}

onMounted(() => {
  void loadProfileSecurity();
});
</script>

<template>
  <div class="mx-auto max-w-4xl space-y-6 px-4 py-5 sm:px-6">
    <div
      v-if="feedbackMsg"
      role="status"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft px-3.5 py-2.5 text-xs font-mono text-ok rounded-ui"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedbackMsg }}</span>
    </div>
    <div
      v-if="errorMsg"
      role="alert"
      class="border border-err/50 bg-err-soft px-3.5 py-2.5 text-xs text-err rounded-ui"
    >
      {{ errorMsg }}
    </div>

    <!-- Identity & Roles -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <div class="flex flex-wrap items-center justify-between gap-3 border-b border-border bg-obi px-4 py-3">
        <div class="flex items-center gap-3 min-w-0">
          <div
            class="flex h-10 w-10 shrink-0 items-center justify-center bg-accent text-sm font-semibold text-accent-fg font-mono rounded-ui"
          >
            {{ auth.initials }}
          </div>
          <div class="min-w-0">
            <h2 class="truncate text-sm font-semibold text-fg">
              {{ auth.principal?.username ?? 'Account' }}
            </h2>
            <p class="truncate text-xs text-muted">
              {{ auth.principal?.email || 'No email configured' }}
            </p>
          </div>
        </div>

        <RouterLink
          to="/account/appearance"
          class="inline-flex h-9 items-center gap-1.5 border border-border bg-card px-3 text-xs font-medium text-fg hover:border-border-strong rounded-ui"
        >
          <Palette class="h-3.5 w-3.5 text-muted" />
          Appearance &amp; Theme
        </RouterLink>
      </div>

      <div class="grid gap-4 p-4 sm:grid-cols-2">
        <div class="space-y-1.5 min-w-0">
          <div class="font-mono text-[10px] uppercase tracking-wider text-muted">Roles</div>
          <div class="flex flex-wrap gap-1.5">
            <span
              v-for="role in auth.principal?.roles ?? []"
              :key="role"
              class="border border-border bg-chip px-2 py-0.5 font-mono text-[11px] font-medium text-fg rounded-ui"
            >
              {{ role }}
            </span>
            <span v-if="!auth.principal?.roles?.length" class="text-xs text-muted">None</span>
          </div>
        </div>

        <div class="space-y-1.5 min-w-0">
          <div class="font-mono text-[10px] uppercase tracking-wider text-muted">
            Effective Permissions ({{ auth.principal?.permissions?.length ?? 0 }})
          </div>
          <div class="flex flex-wrap gap-1">
            <span
              v-for="perm in auth.principal?.permissions ?? []"
              :key="perm"
              class="border border-border bg-bg px-1.5 py-0.5 font-mono text-[10px] text-muted rounded-ui"
            >
              {{ perm }}
            </span>
          </div>
        </div>
      </div>
    </section>

    <!-- Change Password -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <div class="flex items-center gap-2 border-b border-border bg-obi px-4 py-3">
        <Lock class="h-4 w-4 text-muted" />
        <h2 class="text-xs font-semibold uppercase tracking-wider text-fg font-mono">
          Change Password
        </h2>
      </div>
      <form class="p-4 space-y-3" @submit.prevent="handleChangePassword">
        <div class="grid gap-3 sm:grid-cols-3">
          <div class="space-y-1">
            <label for="profile-cur-pw" class="micro-label block">Current Password</label>
            <div class="relative">
              <input
                id="profile-cur-pw"
                v-model="pwForm.current"
                :type="pwForm.showCurrent ? 'text' : 'password'"
                autocomplete="current-password"
                class="field pr-10 text-base sm:text-sm"
                placeholder="Required if set"
              />
              <button
                type="button"
                class="absolute right-2 top-1/2 -translate-y-1/2 text-muted hover:text-fg"
                @click="pwForm.showCurrent = !pwForm.showCurrent"
              >
                <EyeOff v-if="pwForm.showCurrent" class="h-4 w-4" />
                <Eye v-else class="h-4 w-4" />
              </button>
            </div>
          </div>

          <div class="space-y-1">
            <label for="profile-new-pw" class="micro-label block">New Password</label>
            <div class="relative">
              <input
                id="profile-new-pw"
                v-model="pwForm.next"
                :type="pwForm.showNext ? 'text' : 'password'"
                autocomplete="new-password"
                required
                class="field pr-10 text-base sm:text-sm"
              />
              <button
                type="button"
                class="absolute right-2 top-1/2 -translate-y-1/2 text-muted hover:text-fg"
                @click="pwForm.showNext = !pwForm.showNext"
              >
                <EyeOff v-if="pwForm.showNext" class="h-4 w-4" />
                <Eye v-else class="h-4 w-4" />
              </button>
            </div>
          </div>

          <div class="space-y-1">
            <label for="profile-confirm-pw" class="micro-label block">Confirm New Password</label>
            <input
              id="profile-confirm-pw"
              v-model="pwForm.confirm"
              :type="pwForm.showNext ? 'text' : 'password'"
              autocomplete="new-password"
              required
              class="field text-base sm:text-sm"
              :class="pwMismatch ? 'border-err' : ''"
            />
          </div>
        </div>
        <p v-if="pwMismatch" class="text-xs font-mono text-err" role="alert">New passwords do not match.</p>
        <div class="flex justify-end">
          <button
            type="submit"
            class="btn btn-primary"
            :disabled="savingPassword || !pwForm.next || pwMismatch"
          >
            Update Password
          </button>
        </div>
      </form>
    </section>

    <!-- Personal API Keys -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <div class="flex items-center gap-2 border-b border-border bg-obi px-4 py-3">
        <KeyRound class="h-4 w-4 text-muted" />
        <h2 class="text-xs font-semibold uppercase tracking-wider text-fg font-mono">
          Personal API Keys
        </h2>
      </div>

      <div class="p-4 space-y-4">
        <form class="flex flex-col gap-2 sm:flex-row" @submit.prevent="handleCreateKey">
          <input
            v-model="newKeyName"
            type="text"
            placeholder="New API key label (e.g. Recyclarr, Seerr)"
            maxlength="128"
            class="h-10 sm:h-9 flex-1 border border-border bg-bg px-3 text-base sm:text-sm text-fg rounded-ui focus:border-border-strong focus:outline-none"
          />
          <button
            type="submit"
            :disabled="creatingKey || !newKeyName.trim()"
            class="inline-flex h-10 sm:h-9 items-center justify-center gap-1.5 bg-accent px-3.5 text-xs font-semibold text-accent-fg rounded-ui cursor-pointer disabled:opacity-50"
          >
            <Plus class="h-3.5 w-3.5" />
            Create Key
          </button>
        </form>

        <div
          v-if="createdKey"
          class="border border-ok/50 bg-ok-soft p-3 space-y-2 rounded-ui"
        >
          <div class="text-xs font-semibold text-ok">
            API key "{{ createdKey.key.name }}" created — copy it now, it will not be shown again:
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <code
              class="flex-1 min-w-0 break-all border border-border bg-bg px-2.5 py-1.5 font-mono text-xs text-fg rounded-ui"
            >
              {{ createdKey.raw_key }}
            </code>
            <button
              type="button"
              class="inline-flex h-9 items-center gap-1.5 border border-border bg-card px-3 text-xs font-medium text-fg hover:border-border-strong rounded-ui cursor-pointer"
              @click="copyRawKey"
            >
              <Check v-if="copiedRawKey" class="h-3.5 w-3.5 text-ok" />
              <Copy v-else class="h-3.5 w-3.5 text-muted" />
              {{ copiedRawKey ? 'Copied' : 'Copy' }}
            </button>
          </div>
        </div>

        <div v-if="loading" class="text-xs text-muted">Loading API keys...</div>
        <div v-else-if="apiKeys.length === 0" class="text-xs text-muted">
          No API keys created yet.
        </div>
        <div v-else class="divide-y divide-border border border-border rounded-ui">
          <div
            v-for="k in apiKeys"
            :key="String(k.id)"
            class="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5"
          >
            <div class="min-w-0 space-y-0.5">
              <div class="flex items-center gap-2">
                <span class="truncate text-xs font-semibold text-fg">{{ k.name }}</span>
                <code class="border border-border bg-chip px-1.5 py-0.5 font-mono text-[10px] text-muted rounded-ui">
                  {{ k.key_prefix }}…
                </code>
              </div>
              <div class="font-mono text-[11px] text-muted tabular-nums">
                Created {{ formatDate(k.created_at) }} · Last used {{ formatDate(k.last_used_at) }}
              </div>
            </div>
            <button
              type="button"
              class="inline-flex h-8 items-center gap-1 border border-border bg-bg px-2.5 text-xs text-err hover:border-err/50 rounded-ui cursor-pointer"
              @click="pendingDeleteKey = k"
            >
              <Trash2 class="h-3.5 w-3.5" />
              Revoke
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Active Sessions -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <div class="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-obi px-4 py-3">
        <div class="flex items-center gap-2">
          <Laptop class="h-4 w-4 text-muted" />
          <h2 class="text-xs font-semibold uppercase tracking-wider text-fg font-mono">
            Active Sessions ({{ sessions.length }})
          </h2>
        </div>
        <button
          v-if="otherSessionsCount > 0"
          type="button"
          class="btn btn-sm text-err"
          @click="confirmRevokeOthers = true"
        >
          <LogOut class="h-3.5 w-3.5" />
          <span>Revoke Other Sessions ({{ otherSessionsCount }})</span>
        </button>
      </div>

      <div class="p-4">
        <div v-if="loading" class="text-xs text-muted">Loading sessions...</div>
        <div v-else-if="sessions.length === 0" class="text-xs text-muted">
          No active sessions found.
        </div>
        <div v-else class="divide-y divide-border border border-border rounded-ui">
          <div
            v-for="s in sessions"
            :key="String(s.id)"
            class="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5"
          >
            <div class="min-w-0 flex-1 space-y-0.5">
              <div class="flex flex-wrap items-center gap-2">
                <span class="break-all text-xs font-medium text-fg">
                  {{ s.user_agent || 'Unknown client' }}
                </span>
                <span v-if="s.is_current" class="px-1.5 py-0.5 font-mono text-[10px] uppercase bg-ok-soft text-ok rounded-chip">
                  Current
                </span>
              </div>
              <div class="font-mono text-[11px] text-muted tabular-nums">
                IP {{ s.ip_address || 'unknown' }} · Created {{ formatDate(s.created_at) }} · Expires
                {{ formatDate(s.expires_at) }}
              </div>
            </div>
            <button
              type="button"
              class="inline-flex h-8 shrink-0 items-center gap-1 border border-border bg-bg px-2.5 text-xs text-err hover:border-err/50 rounded-ui cursor-pointer"
              @click="pendingRevokeSession = s"
            >
              <Trash2 class="h-3.5 w-3.5" />
              Revoke
            </button>
          </div>
        </div>
      </div>
    </section>

    <ConfirmModal
      :open="pendingDeleteKey !== null"
      title="Revoke API Key"
      :message="`Revoke API key '${pendingDeleteKey?.name ?? ''}'? Integrations using it will immediately lose access.`"
      confirm-label="Revoke Key"
      danger
      :busy="busyAction"
      @close="pendingDeleteKey = null"
      @confirm="confirmDeleteKey"
    />

    <ConfirmModal
      :open="pendingRevokeSession !== null"
      title="Revoke Session"
      message="Revoke this active session? That device will be signed out immediately."
      confirm-label="Revoke Session"
      danger
      :busy="busyAction"
      @close="pendingRevokeSession = null"
      @confirm="confirmRevokeSession"
    />

    <ConfirmModal
      :open="confirmRevokeOthers"
      title="Revoke All Other Sessions"
      :message="`Sign out ${otherSessionsCount} other active session(s)? Your current browser session will remain signed in.`"
      confirm-label="Revoke Others"
      danger
      :busy="busyAction"
      @close="confirmRevokeOthers = false"
      @confirm="handleRevokeOtherSessions"
    />
  </div>
</template>
