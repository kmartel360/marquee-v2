<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue';
import { RouterLink } from 'vue-router';
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  KeyRound,
  Loader2,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Server,
  ShieldCheck,
  Trash2,
  UserCheck,
  X,
} from 'lucide-vue-next';
import PageTabs from '@/components/primitives/PageTabs.vue';
import type { PageTabItem } from '@/components/primitives/types';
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
  testJellyfinAuth,
  testOidcDiscovery,
  type AuthSettingsResponse,
  type ExternalLinkedUserResponse,
  type ExternalServerUserResponse,
  type JellyfinConnectionTestResult,
  type MarqueeUserOptionResponse,
  type OidcDiscoveryTestResult,
} from '@/api/settings';
import { ApiClientError, apiUrl } from '@/lib/api';

type AuthTab = 'local' | 'oidc' | 'plex' | 'jellyfin' | 'forward';
type RoleOption = 'Viewer' | 'User' | 'Moderator' | 'Admin';

interface GroupRoleRow {
  group: string;
  role: RoleOption;
}

const ROLE_OPTIONS: RoleOption[] = ['Viewer', 'User', 'Moderator', 'Admin'];

const FORWARD_AUTH_PRESETS = [
  {
    id: 'authelia',
    label: 'Authelia',
    userHeader: 'Remote-User',
    emailHeader: 'Remote-Email',
    groupsHeader: 'Remote-Groups',
    delimiter: ',',
    description: 'Standard Authelia Forward-Auth headers (comma-separated groups).',
  },
  {
    id: 'authentik',
    label: 'Authentik',
    userHeader: 'X-authentik-username',
    emailHeader: 'X-authentik-email',
    groupsHeader: 'X-authentik-groups',
    delimiter: '|',
    description: 'Authentik Proxy Outpost headers (pipe-delimited groups).',
  },
  {
    id: 'pangolin',
    label: 'Pangolin',
    userHeader: 'Remote-User',
    emailHeader: 'Remote-Email',
    groupsHeader: 'Remote-Groups',
    delimiter: ',',
    description: 'Pangolin tunnel identity headers (configure Trusted Proxies for the tunnel peer IP).',
  },
  {
    id: 'tailscale',
    label: 'Tailscale',
    userHeader: 'Tailscale-User-Login',
    emailHeader: 'Tailscale-User-Login',
    groupsHeader: '',
    delimiter: ',',
    description: 'Tailscale Serve / Funnel identity headers.',
  },
  {
    id: 'cloudflare',
    label: 'Cloudflare Access',
    userHeader: 'Cf-Access-Authenticated-User-Email',
    emailHeader: 'Cf-Access-Authenticated-User-Email',
    groupsHeader: '',
    delimiter: ',',
    description: 'Cloudflare Zero Trust Access authenticated email header.',
  },
  {
    id: 'custom',
    label: 'Custom',
    userHeader: 'Remote-User',
    emailHeader: 'Remote-Email',
    groupsHeader: 'Remote-Groups',
    delimiter: ',',
    description: 'Specify custom reverse-proxy identity header names.',
  },
] as const;

const activeTab = ref<AuthTab>('local');
const loading = ref(true);
const saving = ref(false);
const error = ref('');
const feedback = ref('');
const hasOidcSecret = ref(false);
const trustedProxiesConfigured = ref(false);
const showOidcSecret = ref(false);
const clearOidcSecret = ref(false);
const confirmDisableLocal = ref(false);
const copiedRedirect = ref(false);

const testingOidc = ref(false);
const oidcTestResult = ref<OidcDiscoveryTestResult | null>(null);
const oidcTestError = ref('');

const testingJellyfin = ref(false);
const jellyfinTestResult = ref<JellyfinConnectionTestResult | null>(null);
const jellyfinTestError = ref('');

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
    default_role: 'Viewer' as RoleOption,
    group_claim: 'groups',
    allow_insecure_tls: false,
  },
  oidc_group_rows: [] as GroupRoleRow[],
  plex: {
    enabled: false,
    auto_provision: false,
    default_role: 'Viewer' as RoleOption,
    require_server_access: true,
    allowed_machine_ids_text: '',
  },
  jellyfin: {
    enabled: false,
    server_url: '',
    server_type: 'jellyfin',
    auto_provision: false,
    default_role: 'Viewer' as RoleOption,
    allow_insecure_tls: false,
  },
  forward_auth: {
    enabled: false,
    preset: 'authelia',
    user_header: 'Remote-User',
    email_header: 'Remote-Email',
    groups_header: 'Remote-Groups',
    group_delimiter: ',',
    auto_provision: false,
    default_role: 'Viewer' as RoleOption,
  },
  forward_group_rows: [] as GroupRoleRow[],
});

const savedSnapshot = ref('');

function currentSnapshot(): string {
  return JSON.stringify({
    local_auth_enabled: form.local_auth_enabled,
    session_lifetime_days: form.session_lifetime_days,
    oidc_client_secret: form.oidc_client_secret,
    clearOidcSecret: clearOidcSecret.value,
    oidc: form.oidc,
    oidc_group_rows: form.oidc_group_rows,
    plex: form.plex,
    jellyfin: form.jellyfin,
    forward_auth: form.forward_auth,
    forward_group_rows: form.forward_group_rows,
  });
}

const isDirty = computed(() => savedSnapshot.value !== '' && currentSnapshot() !== savedSnapshot.value);

const oidcRedirectUri = computed(() => {
  if (typeof window === 'undefined') return '/auth/oidc/callback';
  return new URL(apiUrl('/auth/oidc/callback'), window.location.origin).toString();
});

const anyExternalEnabled = computed(
  () =>
    form.oidc.enabled ||
    form.plex.enabled ||
    form.jellyfin.enabled ||
    form.forward_auth.enabled,
);

const tabs = computed<PageTabItem[]>(() => [
  {
    id: 'local',
    label: 'Local & Sessions',
    count: form.local_auth_enabled ? 'ON' : undefined,
    tone: form.local_auth_enabled ? 'ok' : undefined,
  },
  {
    id: 'oidc',
    label: 'OIDC / SSO',
    count: form.oidc.enabled ? 'ON' : undefined,
    tone: form.oidc.enabled ? 'ok' : undefined,
  },
  {
    id: 'plex',
    label: 'Plex Auth',
    count: form.plex.enabled ? 'ON' : undefined,
    tone: form.plex.enabled ? 'ok' : undefined,
  },
  {
    id: 'jellyfin',
    label: 'Jellyfin / Emby',
    count: form.jellyfin.enabled ? 'ON' : undefined,
    tone: form.jellyfin.enabled ? 'ok' : undefined,
  },
  {
    id: 'forward',
    label: 'Forward-Auth',
    count: form.forward_auth.enabled ? 'ON' : undefined,
    tone: form.forward_auth.enabled ? 'ok' : undefined,
  },
]);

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

function normalizeRole(role?: string | null): RoleOption {
  return (ROLE_OPTIONS.includes(role as RoleOption) ? role : 'Viewer') as RoleOption;
}

function mapToRows(map?: Record<string, string> | null): GroupRoleRow[] {
  if (!map) return [];
  return Object.entries(map).map(([group, role]) => ({
    group,
    role: normalizeRole(role),
  }));
}

function rowsToMap(rows: GroupRoleRow[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const row of rows) {
    const key = row.group.trim();
    if (key) {
      out[key] = row.role;
    }
  }
  return out;
}

function applyAuthResponse(a: AuthSettingsResponse): void {
  form.local_auth_enabled = a.local_auth_enabled;
  form.session_lifetime_days = a.session_lifetime_days;
  hasOidcSecret.value = a.has_oidc_client_secret;
  trustedProxiesConfigured.value = Boolean(a.trusted_proxies_configured);
  form.oidc_client_secret = '';
  clearOidcSecret.value = false;
  confirmDisableLocal.value = false;

  form.oidc.enabled = Boolean(a.oidc.enabled);
  form.oidc.display_name = a.oidc.display_name || 'SSO';
  form.oidc.issuer_url = a.oidc.issuer_url || '';
  form.oidc.client_id = a.oidc.client_id || '';
  form.oidc.scopes = a.oidc.scopes || 'openid profile email';
  form.oidc.auto_provision = Boolean(a.oidc.auto_provision);
  form.oidc.default_role = normalizeRole(a.oidc.default_role);
  form.oidc.group_claim = a.oidc.group_claim || 'groups';
  form.oidc.allow_insecure_tls = Boolean(a.oidc.allow_insecure_tls);
  form.oidc_group_rows = mapToRows(a.oidc.group_role_map);

  form.plex.enabled = Boolean(a.plex.enabled);
  form.plex.auto_provision = Boolean(a.plex.auto_provision);
  form.plex.default_role = normalizeRole(a.plex.default_role);
  form.plex.require_server_access = a.plex.require_server_access ?? true;
  form.plex.allowed_machine_ids_text = (a.plex.allowed_machine_ids ?? []).join(', ');
  if (a.plex.allowed_machine_ids?.[0]) {
    selectedPlexMachineId.value = a.plex.allowed_machine_ids[0];
  }

  form.jellyfin.enabled = Boolean(a.jellyfin.enabled);
  form.jellyfin.server_url = a.jellyfin.server_url || '';
  form.jellyfin.server_type = a.jellyfin.server_type || 'jellyfin';
  form.jellyfin.auto_provision = Boolean(a.jellyfin.auto_provision);
  form.jellyfin.default_role = normalizeRole(a.jellyfin.default_role);
  form.jellyfin.allow_insecure_tls = Boolean(a.jellyfin.allow_insecure_tls);

  form.forward_auth.enabled = Boolean(a.forward_auth.enabled);
  form.forward_auth.preset = a.forward_auth.preset || 'authelia';
  form.forward_auth.user_header = a.forward_auth.user_header || 'Remote-User';
  form.forward_auth.email_header = a.forward_auth.email_header || 'Remote-Email';
  form.forward_auth.groups_header = a.forward_auth.groups_header || 'Remote-Groups';
  form.forward_auth.group_delimiter = a.forward_auth.group_delimiter || ',';
  form.forward_auth.auto_provision = Boolean(a.forward_auth.auto_provision);
  form.forward_auth.default_role = normalizeRole(a.forward_auth.default_role);
  form.forward_group_rows = mapToRows(a.forward_auth.group_role_map);

  savedSnapshot.value = currentSnapshot();
}

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [a, servers] = await Promise.all([
      getAuthSettings(),
      listMediaServers().catch(() => [] as MediaServerResponse[]),
    ]);
    mediaServers.value = servers;
    applyAuthResponse(a);

    // Preselect matching Jellyfin/Emby server if configured
    if (!selectedJellyfinServerId.value && jellyfinEmbyServers.value.length > 0) {
      const matched = jellyfinEmbyServers.value.find(
        (s) => s.base_url.replace(/\/+$/, '') === form.jellyfin.server_url.replace(/\/+$/, ''),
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

function toggleLocalAuth(next: boolean): void {
  if (!next && form.local_auth_enabled) {
    confirmDisableLocal.value = true;
    return;
  }
  confirmDisableLocal.value = false;
  form.local_auth_enabled = next;
}

function confirmDisableLocalAuth(): void {
  form.local_auth_enabled = false;
  confirmDisableLocal.value = false;
}

function selectForwardPreset(presetId: string): void {
  const preset = FORWARD_AUTH_PRESETS.find((p) => p.id === presetId);
  form.forward_auth.preset = presetId;
  if (preset && preset.id !== 'custom') {
    form.forward_auth.user_header = preset.userHeader;
    form.forward_auth.email_header = preset.emailHeader;
    form.forward_auth.groups_header = preset.groupsHeader;
    form.forward_auth.group_delimiter = preset.delimiter;
  }
}

async function copyRedirectUri(): Promise<void> {
  try {
    await navigator.clipboard.writeText(oidcRedirectUri.value);
    copiedRedirect.value = true;
    setTimeout(() => {
      copiedRedirect.value = false;
    }, 1800);
  } catch {
    // Clipboard unavailable
  }
}

async function runOidcTest(): Promise<void> {
  testingOidc.value = true;
  oidcTestResult.value = null;
  oidcTestError.value = '';
  try {
    oidcTestResult.value = await testOidcDiscovery({
      issuer_url: form.oidc.issuer_url.trim(),
      allow_insecure_tls: form.oidc.allow_insecure_tls,
    });
  } catch (err) {
    oidcTestError.value =
      err instanceof ApiClientError ? err.message : 'OIDC discovery test failed.';
  } finally {
    testingOidc.value = false;
  }
}

async function runJellyfinTest(): Promise<void> {
  testingJellyfin.value = true;
  jellyfinTestResult.value = null;
  jellyfinTestError.value = '';
  try {
    jellyfinTestResult.value = await testJellyfinAuth({
      server_url: form.jellyfin.server_url.trim(),
      allow_insecure_tls: form.jellyfin.allow_insecure_tls,
    });
  } catch (err) {
    jellyfinTestError.value =
      err instanceof ApiClientError ? err.message : 'Jellyfin / Emby connection test failed.';
  } finally {
    testingJellyfin.value = false;
  }
}

function addOidcGroupRow(): void {
  form.oidc_group_rows.push({ group: '', role: 'Viewer' });
}

function removeOidcGroupRow(idx: number): void {
  form.oidc_group_rows.splice(idx, 1);
}

function addForwardGroupRow(): void {
  form.forward_group_rows.push({ group: '', role: 'Viewer' });
}

function removeForwardGroupRow(idx: number): void {
  form.forward_group_rows.splice(idx, 1);
}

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
  if (srv) {
    if (!form.jellyfin.server_url.trim()) {
      form.jellyfin.server_url = srv.base_url;
    }
    if (srv.server_type === 'emby' || srv.server_type === 'jellyfin') {
      form.jellyfin.server_type = srv.server_type;
    }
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
    const secretPayload = clearOidcSecret.value
      ? ''
      : form.oidc_client_secret.trim() || undefined;
    const saved = await putAuthSettings({
      local_auth_enabled: form.local_auth_enabled,
      session_lifetime_days: form.session_lifetime_days,
      oidc: {
        enabled: form.oidc.enabled,
        display_name: form.oidc.display_name.trim() || 'SSO',
        issuer_url: form.oidc.issuer_url.trim(),
        client_id: form.oidc.client_id.trim(),
        scopes: form.oidc.scopes.trim() || 'openid profile email',
        auto_provision: form.oidc.auto_provision,
        default_role: form.oidc.default_role,
        group_claim: form.oidc.group_claim.trim() || 'groups',
        group_role_map: rowsToMap(form.oidc_group_rows),
        allow_insecure_tls: form.oidc.allow_insecure_tls,
      },
      oidc_client_secret: secretPayload,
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
      jellyfin: {
        enabled: form.jellyfin.enabled,
        server_url: form.jellyfin.server_url.trim(),
        server_type: form.jellyfin.server_type,
        auto_provision: form.jellyfin.auto_provision,
        default_role: form.jellyfin.default_role,
        allow_insecure_tls: form.jellyfin.allow_insecure_tls,
      },
      forward_auth: {
        enabled: form.forward_auth.enabled,
        preset: form.forward_auth.preset,
        user_header: form.forward_auth.user_header.trim() || 'Remote-User',
        email_header: form.forward_auth.email_header.trim() || 'Remote-Email',
        groups_header: form.forward_auth.groups_header.trim(),
        group_delimiter: form.forward_auth.group_delimiter || ',',
        auto_provision: form.forward_auth.auto_provision,
        default_role: form.forward_auth.default_role,
        group_role_map: rowsToMap(form.forward_group_rows),
      },
    });
    applyAuthResponse(saved);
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
    <div class="flex flex-wrap items-start justify-between gap-2">
      <p class="text-sm text-muted">
        Configure local login, OIDC SSO, Plex, Jellyfin / Emby, and Reverse Proxy Forward-Auth.
      </p>
      <span
        v-if="isDirty"
        class="inline-flex items-center gap-1.5 rounded-chip border border-warn/40 bg-warn-soft px-2.5 py-1 font-mono text-[11px] font-semibold text-warn"
      >
        Unsaved changes
      </span>
    </div>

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
      <div class="p-4 sm:p-5 space-y-5">
        <!-- Local -->
        <template v-if="activeTab === 'local'">
          <div class="flex flex-wrap items-center justify-between gap-3 rounded-ui border border-border bg-obi/60 p-3.5">
            <div class="space-y-0.5 min-w-0">
              <div class="text-sm font-semibold text-fg">Local Username &amp; Password Login</div>
              <p class="text-xs text-muted">
                Built-in Marquee accounts. Keep enabled unless another identity provider is tested and active.
              </p>
            </div>
            <label class="inline-flex items-center gap-2 text-xs font-medium text-fg cursor-pointer shrink-0">
              <input
                type="checkbox"
                :checked="form.local_auth_enabled"
                class="accent-[var(--accent)]"
                @change="toggleLocalAuth(($event.target as HTMLInputElement).checked)"
              />
              <span>{{ form.local_auth_enabled ? 'Enabled' : 'Disabled' }}</span>
            </label>
          </div>

          <div
            v-if="confirmDisableLocal"
            class="rounded-ui border border-warn/40 bg-warn-soft p-3.5 space-y-2.5"
            role="alert"
          >
            <div class="flex items-start gap-2 text-xs text-warn">
              <AlertTriangle class="h-4 w-4 shrink-0 mt-0.5" />
              <div class="space-y-1">
                <div class="font-semibold">Disable local password login?</div>
                <p class="text-fg/90">
                  {{
                    anyExternalEnabled
                      ? 'Make sure you have already verified an external provider can sign in as an Admin before saving.'
                      : 'No external authentication provider is enabled right now. Saving with local login disabled will be rejected to prevent lockout.'
                  }}
                </p>
              </div>
            </div>
            <div class="flex flex-wrap items-center gap-2">
              <button type="button" class="btn btn-sm btn-danger" @click="confirmDisableLocalAuth">
                Disable Local Login
              </button>
              <button type="button" class="btn btn-sm" @click="confirmDisableLocal = false">
                Keep Enabled
              </button>
            </div>
          </div>

          <label class="block space-y-1 max-w-xs">
            <span class="micro-label">Session Lifetime (days)</span>
            <input
              v-model.number="form.session_lifetime_days"
              type="number"
              min="1"
              max="365"
              class="field font-mono text-base sm:text-sm"
            />
            <span class="block text-[11px] text-muted">
              Cookie session expiration (1–365 days). Applies to new logins.
            </span>
          </label>

          <div class="space-y-2 pt-2 border-t border-border">
            <div class="micro-label">EXTERNAL IDENTITY PROVIDERS</div>
            <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
              <button
                type="button"
                class="flex items-center justify-between gap-2 rounded-ui border border-border bg-bg px-3.5 py-2.5 text-left transition-colors hover:border-accent/60 cursor-pointer"
                @click="activeTab = 'oidc'"
              >
                <div class="min-w-0">
                  <div class="text-xs font-semibold text-fg">OIDC / OpenID Connect</div>
                  <div class="text-[11px] text-muted truncate">
                    {{ form.oidc.issuer_url || 'Authelia, Authentik, Pocket ID, Keycloak' }}
                  </div>
                </div>
                <span
                  class="px-1.5 py-0.5 font-mono text-[10px] font-semibold rounded-chip shrink-0"
                  :class="form.oidc.enabled ? 'bg-ok-soft text-ok' : 'bg-obi text-muted'"
                >
                  {{ form.oidc.enabled ? 'ON' : 'OFF' }}
                </span>
              </button>

              <button
                type="button"
                class="flex items-center justify-between gap-2 rounded-ui border border-border bg-bg px-3.5 py-2.5 text-left transition-colors hover:border-accent/60 cursor-pointer"
                @click="activeTab = 'plex'"
              >
                <div class="min-w-0">
                  <div class="text-xs font-semibold text-fg">Plex Account SSO</div>
                  <div class="text-[11px] text-muted truncate">
                    Sign in with Plex.tv PIN &amp; explicit access grants
                  </div>
                </div>
                <span
                  class="px-1.5 py-0.5 font-mono text-[10px] font-semibold rounded-chip shrink-0"
                  :class="form.plex.enabled ? 'bg-ok-soft text-ok' : 'bg-obi text-muted'"
                >
                  {{ form.plex.enabled ? 'ON' : 'OFF' }}
                </span>
              </button>

              <button
                type="button"
                class="flex items-center justify-between gap-2 rounded-ui border border-border bg-bg px-3.5 py-2.5 text-left transition-colors hover:border-accent/60 cursor-pointer"
                @click="activeTab = 'jellyfin'"
              >
                <div class="min-w-0">
                  <div class="text-xs font-semibold text-fg">Jellyfin / Emby</div>
                  <div class="text-[11px] text-muted truncate">
                    {{ form.jellyfin.server_url || 'Authenticate against your media server' }}
                  </div>
                </div>
                <span
                  class="px-1.5 py-0.5 font-mono text-[10px] font-semibold rounded-chip shrink-0"
                  :class="form.jellyfin.enabled ? 'bg-ok-soft text-ok' : 'bg-obi text-muted'"
                >
                  {{ form.jellyfin.enabled ? 'ON' : 'OFF' }}
                </span>
              </button>

              <button
                type="button"
                class="flex items-center justify-between gap-2 rounded-ui border border-border bg-bg px-3.5 py-2.5 text-left transition-colors hover:border-accent/60 cursor-pointer"
                @click="activeTab = 'forward'"
              >
                <div class="min-w-0">
                  <div class="text-xs font-semibold text-fg">Reverse Proxy Forward-Auth</div>
                  <div class="text-[11px] text-muted truncate">
                    {{ form.forward_auth.preset }} · {{ form.forward_auth.user_header }}
                  </div>
                </div>
                <span
                  class="px-1.5 py-0.5 font-mono text-[10px] font-semibold rounded-chip shrink-0"
                  :class="form.forward_auth.enabled ? 'bg-ok-soft text-ok' : 'bg-obi text-muted'"
                >
                  {{ form.forward_auth.enabled ? 'ON' : 'OFF' }}
                </span>
              </button>
            </div>
          </div>
        </template>

        <!-- OIDC -->
        <template v-else-if="activeTab === 'oidc'">
          <div class="flex flex-wrap items-center justify-between gap-3 rounded-ui border border-border bg-obi/60 p-3.5">
            <div class="space-y-0.5">
              <div class="text-sm font-semibold text-fg">OIDC / OpenID Connect</div>
              <p class="text-xs text-muted">
                Supports PKCE S256 discovery for Authelia, Authentik, Pocket ID, Keycloak, and Okta.
              </p>
            </div>
            <label class="inline-flex items-center gap-2 text-xs font-medium text-fg cursor-pointer shrink-0">
              <input v-model="form.oidc.enabled" type="checkbox" class="accent-[var(--accent)]" />
              <span>{{ form.oidc.enabled ? 'Enabled' : 'Disabled' }}</span>
            </label>
          </div>

          <div class="rounded-ui border border-border bg-bg p-3 space-y-1.5">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <span class="micro-label">CALLBACK / REDIRECT URI (REGISTER IN YOUR IDP)</span>
              <button type="button" class="btn btn-sm" @click="copyRedirectUri">
                <Check v-if="copiedRedirect" class="h-3.5 w-3.5 text-ok" />
                <Copy v-else class="h-3.5 w-3.5" />
                <span>{{ copiedRedirect ? 'Copied' : 'Copy' }}</span>
              </button>
            </div>
            <code class="block font-mono text-xs text-fg break-all">{{ oidcRedirectUri }}</code>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">Button Display Name</span>
              <input v-model="form.oidc.display_name" type="text" class="field text-base sm:text-sm" placeholder="SSO" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Issuer URL</span>
              <div class="flex items-center gap-1.5">
                <input
                  v-model="form.oidc.issuer_url"
                  type="url"
                  class="field font-mono text-base sm:text-sm flex-1 min-w-0"
                  placeholder="https://auth.example.com"
                />
                <button
                  type="button"
                  class="btn btn-sm shrink-0"
                  :disabled="testingOidc || !form.oidc.issuer_url.trim()"
                  @click="runOidcTest"
                >
                  <Loader2 v-if="testingOidc" class="h-3.5 w-3.5 animate-spin" />
                  <ShieldCheck v-else class="h-3.5 w-3.5" />
                  <span>Test</span>
                </button>
              </div>
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Client ID</span>
              <input v-model="form.oidc.client_id" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
            <div class="space-y-1">
              <div class="flex items-center justify-between gap-2">
                <span class="micro-label">
                  Client Secret
                  <span v-if="hasOidcSecret && !clearOidcSecret" class="text-ok">(stored)</span>
                  <span v-else-if="clearOidcSecret" class="text-warn">(will clear)</span>
                </span>
                <div class="flex items-center gap-1.5">
                  <button
                    v-if="hasOidcSecret && !clearOidcSecret"
                    type="button"
                    class="text-[11px] text-err hover:underline cursor-pointer"
                    @click="clearOidcSecret = true; form.oidc_client_secret = ''"
                  >
                    Clear
                  </button>
                  <button
                    v-if="clearOidcSecret"
                    type="button"
                    class="text-[11px] text-accent hover:underline cursor-pointer"
                    @click="clearOidcSecret = false"
                  >
                    Undo
                  </button>
                </div>
              </div>
              <div class="relative flex items-center">
                <input
                  v-model="form.oidc_client_secret"
                  :type="showOidcSecret ? 'text' : 'password'"
                  :disabled="clearOidcSecret"
                  class="field font-mono text-base sm:text-sm pr-9"
                  :placeholder="hasOidcSecret && !clearOidcSecret ? '•••••••• (leave blank to keep)' : 'Optional for public PKCE clients'"
                  autocomplete="off"
                />
                <button
                  type="button"
                  class="absolute right-2 text-muted hover:text-fg cursor-pointer"
                  :aria-label="showOidcSecret ? 'Hide secret' : 'Show secret'"
                  @click="showOidcSecret = !showOidcSecret"
                >
                  <EyeOff v-if="showOidcSecret" class="h-4 w-4" />
                  <Eye v-else class="h-4 w-4" />
                </button>
              </div>
            </div>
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

          <div v-if="oidcTestResult" class="rounded-ui border border-ok/40 bg-ok-soft p-3 text-xs text-ok space-y-1">
            <div class="font-semibold flex items-center gap-1.5">
              <CheckCircle2 class="h-4 w-4 shrink-0" />
              <span>Discovery document verified</span>
            </div>
            <div class="font-mono text-[11px] text-fg/90 break-all">
              Issuer: {{ oidcTestResult.issuer }}
            </div>
            <div class="font-mono text-[11px] text-muted break-all">
              Auth: {{ oidcTestResult.authorization_endpoint }}
            </div>
          </div>
          <p v-if="oidcTestError" class="alert alert-err" role="alert">{{ oidcTestError }}</p>

          <div class="flex flex-wrap gap-4">
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="form.oidc.auto_provision" type="checkbox" class="accent-[var(--accent)]" />
              <span>Auto-provision new users on first OIDC login</span>
            </label>
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="form.oidc.allow_insecure_tls" type="checkbox" class="accent-[var(--accent)]" />
              <span>Allow Insecure TLS (self-signed IdP cert)</span>
            </label>
          </div>

          <div class="space-y-3 rounded-ui border border-border bg-obi/60 p-3.5">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div class="micro-label">GROUP → ROLE MAPPING</div>
                <p class="text-xs text-muted mt-0.5">
                  Map OIDC token or userinfo group claims to Marquee roles (highest matching role wins).
                </p>
              </div>
              <button type="button" class="btn btn-sm" @click="addOidcGroupRow">
                <Plus class="h-3.5 w-3.5" />
                <span>Add Mapping</span>
              </button>
            </div>
            <label class="block space-y-1 max-w-xs">
              <span class="micro-label">Group Claim Name</span>
              <input v-model="form.oidc.group_claim" type="text" class="field font-mono text-base sm:text-sm" placeholder="groups" />
            </label>
            <div v-if="form.oidc_group_rows.length" class="space-y-2">
              <div
                v-for="(row, idx) in form.oidc_group_rows"
                :key="idx"
                class="flex flex-wrap items-center gap-2"
              >
                <input
                  v-model="row.group"
                  type="text"
                  class="field font-mono text-base sm:text-sm flex-1 min-w-[160px]"
                  placeholder="e.g. marquee-admins"
                />
                <select v-model="row.role" class="field w-auto text-base sm:text-sm">
                  <option v-for="r in ROLE_OPTIONS" :key="r" :value="r">{{ r }}</option>
                </select>
                <button
                  type="button"
                  class="btn btn-sm btn-danger"
                  aria-label="Remove mapping"
                  @click="removeOidcGroupRow(idx)"
                >
                  <X class="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
            <p v-else class="text-xs text-muted">
              No group mappings configured. New users will receive the Default Role ({{ form.oidc.default_role }}).
            </p>
          </div>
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
          <div class="flex flex-wrap items-center justify-between gap-3 rounded-ui border border-border bg-obi/60 p-3.5">
            <div class="space-y-0.5">
              <div class="text-sm font-semibold text-fg">Jellyfin / Emby Authentication</div>
              <p class="text-xs text-muted">
                Verify credentials directly against your Jellyfin or Emby server via AuthenticateByName.
              </p>
            </div>
            <label class="inline-flex items-center gap-2 text-xs font-medium text-fg cursor-pointer shrink-0">
              <input v-model="form.jellyfin.enabled" type="checkbox" class="accent-[var(--accent)]" />
              <span>{{ form.jellyfin.enabled ? 'Enabled' : 'Disabled' }}</span>
            </label>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
            <label class="block space-y-1 sm:col-span-2">
              <span class="micro-label">Server URL</span>
              <div class="flex items-center gap-1.5">
                <input
                  v-model="form.jellyfin.server_url"
                  type="url"
                  class="field font-mono text-base sm:text-sm flex-1 min-w-0"
                  placeholder="http://jellyfin:8096"
                />
                <button
                  type="button"
                  class="btn btn-sm shrink-0"
                  :disabled="testingJellyfin || !form.jellyfin.server_url.trim()"
                  @click="runJellyfinTest"
                >
                  <Loader2 v-if="testingJellyfin" class="h-3.5 w-3.5 animate-spin" />
                  <ShieldCheck v-else class="h-3.5 w-3.5" />
                  <span>Test</span>
                </button>
              </div>
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Server Type</span>
              <select v-model="form.jellyfin.server_type" class="field text-base sm:text-sm">
                <option value="jellyfin">Jellyfin</option>
                <option value="emby">Emby</option>
              </select>
            </label>
          </div>

          <div v-if="jellyfinTestResult" class="rounded-ui border border-ok/40 bg-ok-soft p-3 text-xs text-ok flex items-center gap-2">
            <CheckCircle2 class="h-4 w-4 shrink-0" />
            <span>
              Connected to <strong>{{ jellyfinTestResult.server_name || 'Media Server' }}</strong>
              <span v-if="jellyfinTestResult.version" class="font-mono"> (v{{ jellyfinTestResult.version }})</span>
              <span v-if="jellyfinTestResult.product_name"> · {{ jellyfinTestResult.product_name }}</span>
            </span>
          </div>
          <p v-if="jellyfinTestError" class="alert alert-err" role="alert">{{ jellyfinTestError }}</p>

          <label class="block space-y-1 max-w-xs">
            <span class="micro-label">Default Role (when granting new users)</span>
            <select v-model="form.jellyfin.default_role" class="field text-base sm:text-sm">
              <option v-for="r in ROLE_OPTIONS" :key="r" :value="r">{{ r }}</option>
            </select>
          </label>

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
          <div class="flex flex-wrap items-center justify-between gap-3 rounded-ui border border-border bg-obi/60 p-3.5">
            <div class="space-y-0.5">
              <div class="text-sm font-semibold text-fg">Reverse Proxy Forward-Auth</div>
              <p class="text-xs text-muted">
                Trust authenticated identity headers injected by a reverse proxy (only honored from Trusted Proxies).
              </p>
            </div>
            <label class="inline-flex items-center gap-2 text-xs font-medium text-fg cursor-pointer shrink-0">
              <input v-model="form.forward_auth.enabled" type="checkbox" class="accent-[var(--accent)]" />
              <span>{{ form.forward_auth.enabled ? 'Enabled' : 'Disabled' }}</span>
            </label>
          </div>

          <div
            v-if="!trustedProxiesConfigured"
            class="flex flex-wrap items-start justify-between gap-3 rounded-ui border border-warn/40 bg-warn-soft p-3.5 text-xs"
            role="alert"
          >
            <div class="flex items-start gap-2 min-w-0">
              <AlertTriangle class="h-4 w-4 shrink-0 text-warn mt-0.5" />
              <div class="space-y-0.5">
                <div class="font-semibold text-warn">No Trusted Proxies configured</div>
                <p class="text-fg/90">
                  Forward-Auth headers are ignored until your reverse proxy or tunnel peer IP / CIDR is added to Trusted Proxies.
                </p>
              </div>
            </div>
            <RouterLink to="/settings/general" class="btn btn-sm shrink-0">
              Open Network &amp; URLs
            </RouterLink>
          </div>

          <div class="space-y-2">
            <span class="micro-label block">PROXY / IDENTITY PROVIDER PRESET</span>
            <div class="flex flex-wrap gap-1.5">
              <button
                v-for="p in FORWARD_AUTH_PRESETS"
                :key="p.id"
                type="button"
                class="px-2.5 py-1.5 rounded-ui border text-xs transition-colors cursor-pointer"
                :class="
                  form.forward_auth.preset === p.id
                    ? 'border-accent bg-accent text-accent-fg font-semibold'
                    : 'border-border bg-bg text-fg hover:border-accent/60'
                "
                @click="selectForwardPreset(p.id)"
              >
                {{ p.label }}
              </button>
            </div>
            <p class="text-[11px] text-muted">
              {{ FORWARD_AUTH_PRESETS.find((p) => p.id === form.forward_auth.preset)?.description }}
            </p>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">User Header</span>
              <input
                v-model="form.forward_auth.user_header"
                type="text"
                class="field font-mono text-base sm:text-sm"
                @input="form.forward_auth.preset = 'custom'"
              />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Email Header</span>
              <input
                v-model="form.forward_auth.email_header"
                type="text"
                class="field font-mono text-base sm:text-sm"
                @input="form.forward_auth.preset = 'custom'"
              />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Groups Header (optional)</span>
              <input
                v-model="form.forward_auth.groups_header"
                type="text"
                class="field font-mono text-base sm:text-sm"
                placeholder="Remote-Groups"
                @input="form.forward_auth.preset = 'custom'"
              />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Group Delimiter</span>
              <input
                v-model="form.forward_auth.group_delimiter"
                type="text"
                maxlength="4"
                class="field font-mono text-base sm:text-sm"
                placeholder=","
                @input="form.forward_auth.preset = 'custom'"
              />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Default Role</span>
              <select v-model="form.forward_auth.default_role" class="field text-base sm:text-sm">
                <option v-for="r in ROLE_OPTIONS" :key="r" :value="r">{{ r }}</option>
              </select>
            </label>
          </div>

          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.forward_auth.auto_provision" type="checkbox" class="accent-[var(--accent)]" />
            <span>Auto-provision new users from trusted proxy headers</span>
          </label>

          <div class="space-y-3 rounded-ui border border-border bg-obi/60 p-3.5">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div class="micro-label">GROUP → ROLE MAPPING</div>
                <p class="text-xs text-muted mt-0.5">
                  Map proxy group header values to Marquee roles (highest matching role wins).
                </p>
              </div>
              <button type="button" class="btn btn-sm" @click="addForwardGroupRow">
                <Plus class="h-3.5 w-3.5" />
                <span>Add Mapping</span>
              </button>
            </div>
            <div v-if="form.forward_group_rows.length" class="space-y-2">
              <div
                v-for="(row, idx) in form.forward_group_rows"
                :key="idx"
                class="flex flex-wrap items-center gap-2"
              >
                <input
                  v-model="row.group"
                  type="text"
                  class="field font-mono text-base sm:text-sm flex-1 min-w-[160px]"
                  placeholder="e.g. admins"
                />
                <select v-model="row.role" class="field w-auto text-base sm:text-sm">
                  <option v-for="r in ROLE_OPTIONS" :key="r" :value="r">{{ r }}</option>
                </select>
                <button
                  type="button"
                  class="btn btn-sm btn-danger"
                  aria-label="Remove mapping"
                  @click="removeForwardGroupRow(idx)"
                >
                  <X class="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
            <p v-else class="text-xs text-muted">
              No group mappings configured. New users will receive the Default Role ({{ form.forward_auth.default_role }}).
            </p>
          </div>
        </template>
      </div>

      <footer class="border-t border-border bg-obi px-4 py-2.5 flex flex-wrap items-center justify-between gap-2">
        <button
          v-if="isDirty"
          type="button"
          class="btn btn-sm"
          :disabled="saving"
          @click="load"
        >
          <RotateCcw class="h-3.5 w-3.5" />
          <span>Discard</span>
        </button>
        <div v-else class="text-[11px] font-mono text-muted">
          Changes apply immediately after saving.
        </div>
        <button type="submit" class="btn btn-primary" :disabled="saving">
          <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save Auth Settings</span>
        </button>
      </footer>
    </form>
  </div>
</template>
