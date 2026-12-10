<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue';
import { CheckCircle2, Loader2, Save } from 'lucide-vue-next';
import PageTabs from '@/components/primitives/PageTabs.vue';
import { getAuthSettings, putAuthSettings } from '@/api/settings';
import { ApiClientError } from '@/lib/api';

const activeTab = ref<'local' | 'oidc' | 'plex' | 'jellyfin' | 'forward'>('local');
const loading = ref(true);
const saving = ref(false);
const error = ref('');
const feedback = ref('');
const hasOidcSecret = ref(false);

const form = reactive({
  local_auth_enabled: true,
  session_lifetime_days: 14,
  oidc_client_secret: '',
  oidc: {
    enabled: false,
    display_name: 'SSO',
    issuer_url: '',
    client_id: '',
    scopes: 'openid profile email',
    auto_provision: false,
    default_role: 'Viewer',
    allow_insecure_tls: false,
  },
  plex: {
    enabled: false,
    auto_provision: false,
    default_role: 'Viewer',
    require_server_access: true,
    allowed_machine_ids_text: '',
  },
  jellyfin: {
    enabled: false,
    base_url: '',
    auto_provision: false,
    default_role: 'Viewer',
    allow_insecure_tls: false,
  },
  forward_auth: {
    enabled: false,
    user_header: 'Remote-User',
    email_header: 'Remote-Email',
    groups_header: 'Remote-Groups',
    auto_provision: false,
    default_role: 'Viewer',
  },
});

const tabs = [
  { id: 'local', label: 'Local & Sessions' },
  { id: 'oidc', label: 'OIDC / SSO' },
  { id: 'plex', label: 'Plex Auth' },
  { id: 'jellyfin', label: 'Jellyfin Auth' },
  { id: 'forward', label: 'Forward-Auth' },
];

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const a = await getAuthSettings();
    form.local_auth_enabled = a.local_auth_enabled;
    form.session_lifetime_days = a.session_lifetime_days;
    hasOidcSecret.value = a.has_oidc_client_secret;
    form.oidc_client_secret = '';
    Object.assign(form.oidc, a.oidc);
    form.plex.enabled = Boolean(a.plex.enabled);
    form.plex.auto_provision = Boolean(a.plex.auto_provision);
    form.plex.default_role = a.plex.default_role || 'Viewer';
    form.plex.require_server_access = a.plex.require_server_access ?? true;
    form.plex.allowed_machine_ids_text = (a.plex.allowed_machine_ids ?? []).join(', ');
    Object.assign(form.jellyfin, a.jellyfin);
    Object.assign(form.forward_auth, a.forward_auth);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load authentication settings.';
  } finally {
    loading.value = false;
  }
}

async function save(): Promise<void> {
  saving.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const saved = await putAuthSettings({
      local_auth_enabled: form.local_auth_enabled,
      session_lifetime_days: form.session_lifetime_days,
      oidc: { ...form.oidc },
      oidc_client_secret: form.oidc_client_secret.trim() || undefined,
      plex: {
        enabled: form.plex.enabled,
        auto_provision: form.plex.auto_provision,
        default_role: form.plex.default_role,
        require_server_access: form.plex.require_server_access,
        allowed_machine_ids: form.plex.allowed_machine_ids_text
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
      },
      jellyfin: { ...form.jellyfin },
      forward_auth: { ...form.forward_auth },
    });
    hasOidcSecret.value = saved.has_oidc_client_secret;
    form.oidc_client_secret = '';
    feedback.value = 'Authentication settings saved.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save authentication settings.';
  } finally {
    saving.value = false;
  }
}

onMounted(() => void load());
</script>

<template>
  <div class="space-y-4 max-w-4xl min-w-0">
    <p class="text-sm text-muted">
      Configure local password login, OIDC single sign-on, Plex/Jellyfin identity providers, and trusted reverse-proxy Forward-Auth.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Authentication providers" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading auth settings…</div>

    <form v-else class="border border-border bg-card rounded-ui overflow-hidden" @submit.prevent="save">
      <div class="p-4 space-y-4">
        <!-- Local -->
        <template v-if="activeTab === 'local'">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.local_auth_enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enable Local Username &amp; Password Login</span>
          </label>
          <label class="block space-y-1 max-w-xs">
            <span class="micro-label">Session Lifetime (days)</span>
            <input v-model.number="form.session_lifetime_days" type="number" min="1" max="365" class="field font-mono text-base sm:text-sm" />
          </label>
        </template>

        <!-- OIDC -->
        <template v-else-if="activeTab === 'oidc'">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.oidc.enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enable OIDC / OpenID Connect</span>
          </label>
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">Display Name</span>
              <input v-model="form.oidc.display_name" type="text" class="field text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Issuer URL</span>
              <input v-model="form.oidc.issuer_url" type="url" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Client ID</span>
              <input v-model="form.oidc.client_id" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Client Secret {{ hasOidcSecret ? '(configured)' : '' }}</span>
              <input
                v-model="form.oidc_client_secret"
                type="password"
                class="field font-mono text-base sm:text-sm"
                :placeholder="hasOidcSecret ? '•••••••• (leave blank to keep)' : ''"
                autocomplete="off"
              />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Scopes</span>
              <input v-model="form.oidc.scopes" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Default Role</span>
              <input v-model="form.oidc.default_role" type="text" class="field text-base sm:text-sm" />
            </label>
          </div>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.oidc.auto_provision" type="checkbox" class="accent-[var(--accent)]" />
            <span>Auto-provision new users on first OIDC login</span>
          </label>
        </template>

        <!-- Plex -->
        <template v-else-if="activeTab === 'plex'">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.plex.enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enable Sign in with Plex</span>
          </label>
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">Default Role</span>
              <input v-model="form.plex.default_role" type="text" class="field text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Allowed Machine IDs (comma-separated)</span>
              <input v-model="form.plex.allowed_machine_ids_text" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
          </div>
          <div class="flex flex-wrap gap-4">
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="form.plex.require_server_access" type="checkbox" class="accent-[var(--accent)]" />
              <span>Require access to an allowed Plex server</span>
            </label>
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="form.plex.auto_provision" type="checkbox" class="accent-[var(--accent)]" />
              <span>Auto-provision new users</span>
            </label>
          </div>
        </template>

        <!-- Jellyfin -->
        <template v-else-if="activeTab === 'jellyfin'">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.jellyfin.enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enable Sign in with Jellyfin</span>
          </label>
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">Jellyfin Base URL</span>
              <input v-model="form.jellyfin.base_url" type="url" class="field font-mono text-base sm:text-sm" placeholder="http://jellyfin:8096" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Default Role</span>
              <input v-model="form.jellyfin.default_role" type="text" class="field text-base sm:text-sm" />
            </label>
          </div>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.jellyfin.auto_provision" type="checkbox" class="accent-[var(--accent)]" />
            <span>Auto-provision new users</span>
          </label>
        </template>

        <!-- Forward-Auth -->
        <template v-else>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.forward_auth.enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enable Reverse-Proxy Forward-Auth (requires TRUSTED_PROXIES)</span>
          </label>
          <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">User Header</span>
              <input v-model="form.forward_auth.user_header" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Email Header</span>
              <input v-model="form.forward_auth.email_header" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Groups Header</span>
              <input v-model="form.forward_auth.groups_header" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
          </div>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.forward_auth.auto_provision" type="checkbox" class="accent-[var(--accent)]" />
            <span>Auto-provision new users from trusted proxy headers</span>
          </label>
        </template>
      </div>

      <footer class="border-t border-border bg-obi px-4 py-2.5 flex justify-end">
        <button type="submit" class="btn btn-primary" :disabled="saving">
          <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save Auth Settings</span>
        </button>
      </footer>
    </form>
  </div>
</template>
