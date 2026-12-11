<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue';
import {
  CheckCircle2,
  ExternalLink,
  KeyRound,
  Loader2,
  RefreshCw,
  Save,
  Server,
  Trash2,
  UserCheck,
} from 'lucide-vue-next';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  listMediaServers,
  pollPlexPin,
  startPlexPin,
  type DiscoveredPlexServer,
  type MediaServerResponse,
} from '@/api/integrations';
import {
  getAuthSettings,
  grantExternalAuthUser,
  listJellyfinAuthUsers,
  listPlexAuthUsers,
  putAuthSettings,
  revokeExternalAuthUser,
  type ExternalLinkedUserResponse,
  type ExternalServerUserResponse,
  type MarqueeUserOptionResponse,
} from '@/api/settings';
import { ApiClientError } from '@/lib/api';

const activeTab = ref<'local' | 'oidc' | 'plex' | 'jellyfin' | 'forward'>('local');
const loading = ref(true);
const saving = ref(false);
const error = ref('');
const feedback = ref('');
const hasOidcSecret = ref(false);

const mediaServers = ref<MediaServerResponse[]>([]);
const jellyfinEmbyServers = computed(() =>
  mediaServers.value.filter((s) => s.server_type === 'jellyfin' || s.server_type === 'emby'),
);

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

const ROLE_OPTIONS = ['Viewer', 'User', 'Moderator', 'Admin'] as const;

// ── Plex Explicit Access Grant State ───────────────────────────────────────
const plexPolling = ref(false);
const plexAuthUrl = ref<string | null>(null);
const plexDiscoveryToken = ref<string | null>(null);
const plexServers = ref<DiscoveredPlexServer[]>([]);
const selectedPlexMachineId = ref<string>('');
const plexServerUsers = ref<ExternalServerUserResponse[]>([]);
const plexLinkedUsers = ref<ExternalLinkedUserResponse[]>([]);
const plexMarqueeUsers = ref<MarqueeUserOptionResponse[]>([]);
const plexGrantSelection = reactive<Record<string, string>>({});
const loadingPlexUsers = ref(false);
const busyPlexId = ref<string | null>(null);
let plexTimer: ReturnType<typeof setInterval> | null = null;

// ── Jellyfin / Emby Explicit Access Grant State ────────────────────────────
const selectedJellyfinServerId = ref<string>('');
const jellyfinServerUsers = ref<ExternalServerUserResponse[]>([]);
const jellyfinLinkedUsers = ref<ExternalLinkedUserResponse[]>([]);
const jellyfinMarqueeUsers = ref<MarqueeUserOptionResponse[]>([]);
const jellyfinGrantSelection = reactive<Record<string, string>>({});
const loadingJellyfinUsers = ref(false);
const busyJellyfinId = ref<string | null>(null);

const tabs = [
  { id: 'local', label: 'Local & Sessions' },
  { id: 'oidc', label: 'OIDC / SSO' },
  { id: 'plex', label: 'Plex Auth' },
  { id: 'jellyfin', label: 'Jellyfin / Emby Auth' },
  { id: 'forward', label: 'Forward-Auth' },
];

let isDisposed = false;
let plexSessionSeq = 0;

function stopPlexPolling(): void {
  plexSessionSeq += 1;
  if (plexTimer) {
    clearInterval(plexTimer);
    plexTimer = null;
  }
  plexPolling.value = false;
}

onBeforeUnmount(() => {
  isDisposed = true;
  stopPlexPolling();
});

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [a, servers] = await Promise.all([
      getAuthSettings(),
      listMediaServers().catch(() => [] as MediaServerResponse[]),
    ]);
    mediaServers.value = servers;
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
    if (a.plex.allowed_machine_ids?.[0]) {
      selectedPlexMachineId.value = a.plex.allowed_machine_ids[0];
    }
    Object.assign(form.jellyfin, a.jellyfin);
    Object.assign(form.forward_auth, a.forward_auth);

    // Preselect matching Jellyfin/Emby server if configured
    if (!selectedJellyfinServerId.value && jellyfinEmbyServers.value.length > 0) {
      const matched = jellyfinEmbyServers.value.find(
        (s) => s.base_url.replace(/\/+$/, '') === form.jellyfin.base_url.replace(/\/+$/, ''),
      );
      selectedJellyfinServerId.value = String((matched ?? jellyfinEmbyServers.value[0]).id);
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load authentication settings.';
  } finally {
    loading.value = false;
  }
}

watch(activeTab, (tab) => {
  if (tab === 'plex') void loadPlexUsers();
  else if (tab === 'jellyfin') void loadJellyfinUsers();
});

async function beginPlexDiscovery(): Promise<void> {
  stopPlexPolling();
  const seq = plexSessionSeq;
  error.value = '';
  feedback.value = '';
  plexPolling.value = true;
  try {
    const pin = await startPlexPin();
    if (isDisposed || seq !== plexSessionSeq) {
      return;
    }
    plexAuthUrl.value = pin.auth_url;
    window.open(pin.auth_url, '_blank', 'noopener,noreferrer');

    const startedAt = Date.now();
    plexTimer = setInterval(async () => {
      if (isDisposed || seq !== plexSessionSeq) {
        stopPlexPolling();
        return;
      }
      if (Date.now() - startedAt > 180_000) {
        stopPlexPolling();
        error.value = 'Plex sign-in timed out.';
        return;
      }
      try {
        const res = await pollPlexPin(pin.pin_id);
        if (res.status === 'authenticated') {
          stopPlexPolling();
          plexDiscoveryToken.value = res.discovery_token;
          plexServers.value = res.servers ?? [];
          if (plexServers.value.length > 0) {
            pickPlexAuthServer(plexServers.value[0]);
          }
          feedback.value = `Signed in to Plex — discovered ${plexServers.value.length} server(s).`;
        }
      } catch (err) {
        stopPlexPolling();
        error.value = err instanceof ApiClientError ? err.message : 'Plex discovery failed.';
      }
    }, 2000);
  } catch (err) {
    stopPlexPolling();
    error.value = err instanceof ApiClientError ? err.message : 'Failed to start Plex sign-in.';
  }
}

function pickPlexAuthServer(srv: DiscoveredPlexServer): void {
  selectedPlexMachineId.value = srv.machine_id;
  const existing = form.plex.allowed_machine_ids_text
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
  if (!existing.includes(srv.machine_id)) {
    existing.push(srv.machine_id);
    form.plex.allowed_machine_ids_text = existing.join(', ');
  }
  void loadPlexUsers();
}

async function loadPlexUsers(): Promise<void> {
  loadingPlexUsers.value = true;
  error.value = '';
  try {
    const res = await listPlexAuthUsers({
      discovery_token: plexDiscoveryToken.value,
      machine_id: selectedPlexMachineId.value || null,
    });
    plexServerUsers.value = res.server_users;
    plexLinkedUsers.value = res.linked_users;
    plexMarqueeUsers.value = res.marquee_users;
    for (const u of res.server_users) {
      if (!plexGrantSelection[u.external_id]) {
        plexGrantSelection[u.external_id] = `create:${form.plex.default_role || 'Viewer'}`;
      }
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load Plex server users.';
  } finally {
    loadingPlexUsers.value = false;
  }
}

async function loadJellyfinUsers(): Promise<void> {
  loadingJellyfinUsers.value = true;
  error.value = '';
  try {
    const res = await listJellyfinAuthUsers({
      media_server_id: selectedJellyfinServerId.value || null,
    });
    jellyfinServerUsers.value = res.server_users;
    jellyfinLinkedUsers.value = res.linked_users;
    jellyfinMarqueeUsers.value = res.marquee_users;
    for (const u of res.server_users) {
      if (!jellyfinGrantSelection[u.external_id]) {
        jellyfinGrantSelection[u.external_id] = `create:${form.jellyfin.default_role || 'Viewer'}`;
      }
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load Jellyfin / Emby server users.';
  } finally {
    loadingJellyfinUsers.value = false;
  }
}

function onSelectJellyfinServer(): void {
  const srv = jellyfinEmbyServers.value.find((s) => String(s.id) === selectedJellyfinServerId.value);
  if (srv && !form.jellyfin.base_url.trim()) {
    form.jellyfin.base_url = srv.base_url;
  }
  void loadJellyfinUsers();
}

async function handleGrantUser(provider: 'plex' | 'jellyfin', u: ExternalServerUserResponse): Promise<void> {
  const selectionMap = provider === 'plex' ? plexGrantSelection : jellyfinGrantSelection;
  const choice = selectionMap[u.external_id] || `create:${provider === 'plex' ? form.plex.default_role : form.jellyfin.default_role}`;
  const isLink = choice.startsWith('link:');
  const target = choice.slice(choice.indexOf(':') + 1);

  if (provider === 'plex') busyPlexId.value = u.external_id;
  else busyJellyfinId.value = u.external_id;
  error.value = '';
  feedback.value = '';
  try {
    await grantExternalAuthUser(provider, {
      external_id: u.external_id,
      external_username: u.username,
      external_email: u.email ?? null,
      mode: isLink ? 'link' : 'create',
      marquee_user_id: isLink ? target : null,
      role: isLink ? null : target,
    });
    feedback.value = `Granted Marquee access to ${u.username}.`;
    if (provider === 'plex') await loadPlexUsers();
    else await loadJellyfinUsers();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : `Failed to grant access to ${u.username}.`;
  } finally {
    if (provider === 'plex') busyPlexId.value = null;
    else busyJellyfinId.value = null;
  }
}

async function handleRevokeUser(provider: 'plex' | 'jellyfin', externalId: string, label: string): Promise<void> {
  if (provider === 'plex') busyPlexId.value = externalId;
  else busyJellyfinId.value = externalId;
  error.value = '';
  feedback.value = '';
  try {
    await revokeExternalAuthUser(provider, externalId);
    feedback.value = `Revoked Marquee access for ${label}.`;
    if (provider === 'plex') await loadPlexUsers();
    else await loadJellyfinUsers();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : `Failed to revoke access for ${label}.`;
  } finally {
    if (provider === 'plex') busyPlexId.value = null;
    else busyJellyfinId.value = null;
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
      Configure local login, OIDC SSO, and explicit-grant Plex / Jellyfin / Emby authentication.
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
              <select v-model="form.oidc.default_role" class="field text-base sm:text-sm">
                <option v-for="r in ROLE_OPTIONS" :key="r" :value="r">{{ r }}</option>
              </select>
            </label>
          </div>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.oidc.auto_provision" type="checkbox" class="accent-[var(--accent)]" />
            <span>Auto-provision new users on first OIDC login</span>
          </label>
        </template>

        <!-- Plex Auth + Explicit Access Grants -->
        <template v-else-if="activeTab === 'plex'">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.plex.enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enable Sign in with Plex</span>
          </label>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">Default Role (when granting new users)</span>
              <select v-model="form.plex.default_role" class="field text-base sm:text-sm">
                <option v-for="r in ROLE_OPTIONS" :key="r" :value="r">{{ r }}</option>
              </select>
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Allowed Server Machine IDs</span>
              <input v-model="form.plex.allowed_machine_ids_text" type="text" class="field font-mono text-base sm:text-sm" placeholder="Auto-filled when you pick a Plex server" />
            </label>
          </div>

          <div class="flex flex-wrap gap-4">
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="form.plex.require_server_access" type="checkbox" class="accent-[var(--accent)]" />
              <span>Require access to an allowed Plex server</span>
            </label>
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="form.plex.auto_provision" type="checkbox" class="accent-[var(--accent)]" />
              <span>Auto-provision all server users (unchecked = explicit grant required)</span>
            </label>
          </div>

          <!-- Step 1: Discover Plex Server & Users -->
          <div class="space-y-3 rounded-ui border border-border bg-obi/60 p-3.5">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div class="micro-label">PLEX SERVER USERS &amp; EXPLICIT ACCESS GRANTS</div>
                <p class="text-xs text-muted mt-0.5">
                  Sign in with your Plex admin account to pull users who have access to your server, then explicitly grant Marquee access per user.
                </p>
              </div>
              <button
                type="button"
                class="btn btn-sm btn-primary shrink-0"
                :disabled="plexPolling"
                @click="beginPlexDiscovery"
              >
                <Loader2 v-if="plexPolling" class="h-3.5 w-3.5 animate-spin" />
                <KeyRound v-else class="h-3.5 w-3.5" />
                <span>{{ plexPolling ? 'Waiting for Plex…' : plexDiscoveryToken ? 'Re-authenticate Plex' : 'Sign in with Plex' }}</span>
              </button>
            </div>

            <div v-if="plexPolling && plexAuthUrl" class="flex items-center justify-between gap-2 rounded-ui border border-border bg-bg px-3 py-2 text-xs">
              <span class="text-muted">Complete sign-in in Plex:</span>
              <a :href="plexAuthUrl" target="_blank" rel="noopener noreferrer" class="btn btn-sm">
                <ExternalLink class="h-3.5 w-3.5" />
                <span>Open Plex</span>
              </a>
            </div>

            <div v-if="plexServers.length" class="flex flex-wrap items-center gap-1.5">
              <button
                v-for="srv in plexServers"
                :key="srv.machine_id"
                type="button"
                class="px-2.5 py-1 rounded-ui border text-xs flex items-center gap-1.5 cursor-pointer"
                :class="selectedPlexMachineId === srv.machine_id ? 'border-accent bg-accent text-accent-fg font-semibold' : 'border-border bg-bg text-fg'"
                @click="pickPlexAuthServer(srv)"
              >
                <Server class="h-3.5 w-3.5" />
                <span>{{ srv.name }}</span>
              </button>
              <button type="button" class="btn btn-sm" :disabled="loadingPlexUsers" @click="loadPlexUsers">
                <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': loadingPlexUsers }" />
                <span>Refresh Users</span>
              </button>
            </div>

            <!-- Discovered Plex Server Users -->
            <div v-if="plexServerUsers.length" class="divide-y divide-border rounded-ui border border-border bg-bg">
              <div
                v-for="u in plexServerUsers"
                :key="u.external_id"
                class="flex flex-wrap items-center justify-between gap-2 px-3 py-2.5 text-xs"
              >
                <div class="min-w-0 space-y-0.5">
                  <div class="flex flex-wrap items-center gap-1.5">
                    <span class="font-semibold text-fg">{{ u.username }}</span>
                    <span v-if="u.is_owner" class="chip text-info">OWNER</span>
                    <span v-if="u.linked_user_id" class="chip text-ok">ACCESS GRANTED</span>
                  </div>
                  <div class="text-[11px] text-muted">
                    <span v-if="u.email">{{ u.email }}</span>
                    <span v-if="u.linked_username"> · Linked to {{ u.linked_username }} ({{ u.linked_roles.join(', ') }})</span>
                  </div>
                </div>
                <div class="flex flex-wrap items-center gap-1.5 shrink-0">
                  <button
                    v-if="u.linked_user_id"
                    type="button"
                    class="btn btn-sm btn-danger"
                    :disabled="busyPlexId === u.external_id"
                    @click="handleRevokeUser('plex', u.external_id, u.username)"
                  >
                    <Trash2 class="h-3.5 w-3.5" />
                    <span>Revoke</span>
                  </button>
                  <template v-else>
                    <select v-model="plexGrantSelection[u.external_id]" class="field w-auto text-base sm:text-xs">
                      <optgroup label="Create New Marquee User">
                        <option v-for="r in ROLE_OPTIONS" :key="r" :value="`create:${r}`">New user ({{ r }})</option>
                      </optgroup>
                      <optgroup v-if="plexMarqueeUsers.length" label="Link to Existing User">
                        <option v-for="mu in plexMarqueeUsers" :key="mu.id" :value="`link:${mu.id}`">
                          Link → {{ mu.username }}
                        </option>
                      </optgroup>
                    </select>
                    <button
                      type="button"
                      class="btn btn-sm btn-primary"
                      :disabled="busyPlexId === u.external_id"
                      @click="handleGrantUser('plex', u)"
                    >
                      <UserCheck class="h-3.5 w-3.5" />
                      <span>Grant Access</span>
                    </button>
                  </template>
                </div>
              </div>
            </div>

            <!-- Currently Granted Plex Accounts -->
            <div class="space-y-1.5 pt-1">
              <span class="micro-label block">Currently Granted Plex Accounts ({{ plexLinkedUsers.length }})</span>
              <p v-if="!plexLinkedUsers.length" class="text-xs text-muted">
                No Plex accounts have been explicitly granted access yet.
              </p>
              <div v-else class="divide-y divide-border rounded-ui border border-border bg-bg">
                <div
                  v-for="lu in plexLinkedUsers"
                  :key="lu.external_id"
                  class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs"
                >
                  <div class="min-w-0">
                    <span class="font-semibold text-fg">{{ lu.username }}</span>
                    <span class="ml-2 font-mono text-[11px] text-muted">
                      Plex: {{ lu.external_username || lu.external_email || lu.external_id }} · {{ lu.roles.join(', ') }}
                    </span>
                  </div>
                  <button
                    type="button"
                    class="btn btn-sm btn-danger"
                    :disabled="busyPlexId === lu.external_id"
                    @click="handleRevokeUser('plex', lu.external_id, lu.username)"
                  >
                    <Trash2 class="h-3.5 w-3.5" />
                    <span>Revoke</span>
                  </button>
                </div>
              </div>
            </div>
          </div>
        </template>

        <!-- Jellyfin / Emby Auth + Explicit Access Grants (Same Model as Plex!) -->
        <template v-else-if="activeTab === 'jellyfin'">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.jellyfin.enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enable Sign in with Jellyfin / Emby</span>
          </label>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">Jellyfin / Emby Base URL</span>
              <input v-model="form.jellyfin.base_url" type="url" class="field font-mono text-base sm:text-sm" placeholder="http://jellyfin:8096" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Default Role (when granting new users)</span>
              <select v-model="form.jellyfin.default_role" class="field text-base sm:text-sm">
                <option v-for="r in ROLE_OPTIONS" :key="r" :value="r">{{ r }}</option>
              </select>
            </label>
          </div>

          <div class="flex flex-wrap gap-4">
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="form.jellyfin.auto_provision" type="checkbox" class="accent-[var(--accent)]" />
              <span>Auto-provision all server users (unchecked = explicit grant required)</span>
            </label>
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="form.jellyfin.allow_insecure_tls" type="checkbox" class="accent-[var(--accent)]" />
              <span>Allow Insecure TLS</span>
            </label>
          </div>

          <!-- Discover Jellyfin / Emby Server Users & Explicit Access Grants -->
          <div class="space-y-3 rounded-ui border border-border bg-obi/60 p-3.5">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div class="micro-label">JELLYFIN / EMBY SERVER USERS &amp; EXPLICIT ACCESS GRANTS</div>
                <p class="text-xs text-muted mt-0.5">
                  Select a connected Jellyfin or Emby server to pull its user list, then explicitly grant Marquee access per user.
                </p>
              </div>
              <div class="flex items-center gap-2">
                <select
                  v-if="jellyfinEmbyServers.length"
                  v-model="selectedJellyfinServerId"
                  class="field w-auto text-base sm:text-xs"
                  @change="onSelectJellyfinServer"
                >
                  <option value="">Select server…</option>
                  <option v-for="s in jellyfinEmbyServers" :key="String(s.id)" :value="String(s.id)">
                    {{ s.name }} ({{ s.server_type }})
                  </option>
                </select>
                <button
                  type="button"
                  class="btn btn-sm"
                  :disabled="loadingJellyfinUsers || !selectedJellyfinServerId"
                  @click="loadJellyfinUsers"
                >
                  <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': loadingJellyfinUsers }" />
                  <span>Load Users</span>
                </button>
              </div>
            </div>

            <p v-if="!jellyfinEmbyServers.length" class="text-xs text-muted">
              Connect a Jellyfin or Emby server in <strong>Settings → Media Servers</strong> first to pull its user list.
            </p>

            <!-- Discovered Jellyfin / Emby Server Users -->
            <div v-if="jellyfinServerUsers.length" class="divide-y divide-border rounded-ui border border-border bg-bg">
              <div
                v-for="u in jellyfinServerUsers"
                :key="u.external_id"
                class="flex flex-wrap items-center justify-between gap-2 px-3 py-2.5 text-xs"
              >
                <div class="min-w-0 space-y-0.5">
                  <div class="flex flex-wrap items-center gap-1.5">
                    <span class="font-semibold text-fg">{{ u.username }}</span>
                    <span v-if="u.is_admin" class="chip text-info">SERVER ADMIN</span>
                    <span v-if="u.disabled" class="chip text-warn">DISABLED</span>
                    <span v-if="u.linked_user_id" class="chip text-ok">ACCESS GRANTED</span>
                  </div>
                  <div v-if="u.linked_username" class="text-[11px] text-muted">
                    Linked to {{ u.linked_username }} ({{ u.linked_roles.join(', ') }})
                  </div>
                </div>
                <div class="flex flex-wrap items-center gap-1.5 shrink-0">
                  <button
                    v-if="u.linked_user_id"
                    type="button"
                    class="btn btn-sm btn-danger"
                    :disabled="busyJellyfinId === u.external_id"
                    @click="handleRevokeUser('jellyfin', u.external_id, u.username)"
                  >
                    <Trash2 class="h-3.5 w-3.5" />
                    <span>Revoke</span>
                  </button>
                  <template v-else>
                    <select v-model="jellyfinGrantSelection[u.external_id]" class="field w-auto text-base sm:text-xs">
                      <optgroup label="Create New Marquee User">
                        <option v-for="r in ROLE_OPTIONS" :key="r" :value="`create:${r}`">New user ({{ r }})</option>
                      </optgroup>
                      <optgroup v-if="jellyfinMarqueeUsers.length" label="Link to Existing User">
                        <option v-for="mu in jellyfinMarqueeUsers" :key="mu.id" :value="`link:${mu.id}`">
                          Link → {{ mu.username }}
                        </option>
                      </optgroup>
                    </select>
                    <button
                      type="button"
                      class="btn btn-sm btn-primary"
                      :disabled="busyJellyfinId === u.external_id"
                      @click="handleGrantUser('jellyfin', u)"
                    >
                      <UserCheck class="h-3.5 w-3.5" />
                      <span>Grant Access</span>
                    </button>
                  </template>
                </div>
              </div>
            </div>

            <!-- Currently Granted Jellyfin / Emby Accounts -->
            <div class="space-y-1.5 pt-1">
              <span class="micro-label block">Currently Granted Jellyfin / Emby Accounts ({{ jellyfinLinkedUsers.length }})</span>
              <p v-if="!jellyfinLinkedUsers.length" class="text-xs text-muted">
                No Jellyfin or Emby accounts have been explicitly granted access yet.
              </p>
              <div v-else class="divide-y divide-border rounded-ui border border-border bg-bg">
                <div
                  v-for="lu in jellyfinLinkedUsers"
                  :key="lu.external_id"
                  class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs"
                >
                  <div class="min-w-0">
                    <span class="font-semibold text-fg">{{ lu.username }}</span>
                    <span class="ml-2 font-mono text-[11px] text-muted">
                      Server User: {{ lu.external_username || lu.external_id }} · {{ lu.roles.join(', ') }}
                    </span>
                  </div>
                  <button
                    type="button"
                    class="btn btn-sm btn-danger"
                    :disabled="busyJellyfinId === lu.external_id"
                    @click="handleRevokeUser('jellyfin', lu.external_id, lu.username)"
                  >
                    <Trash2 class="h-3.5 w-3.5" />
                    <span>Revoke</span>
                  </button>
                </div>
              </div>
            </div>
          </div>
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
