import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { createMemoryHistory, createRouter } from 'vue-router';
import { i18n } from '@/i18n';
import MediaServersSettingsView from '@/views/settings/MediaServersSettingsView.vue';
import NotificationsSettingsView from '@/views/settings/NotificationsSettingsView.vue';
import IntegrationsSettingsView from '@/views/settings/IntegrationsSettingsView.vue';
import MetadataSettingsView from '@/views/settings/MetadataSettingsView.vue';
import AuthSettingsView from '@/views/settings/AuthSettingsView.vue';
import IamSettingsView from '@/views/settings/IamSettingsView.vue';
import SecuritySettingsView from '@/views/settings/SecuritySettingsView.vue';
import SystemSettingsView from '@/views/settings/SystemSettingsView.vue';

vi.mock('@/api/integrations', () => ({
  listMediaServers: vi.fn().mockResolvedValue([
    {
      id: '1',
      name: 'Living Room Plex',
      server_type: 'plex',
      base_url: 'http://plex:32400',
      enabled: true,
      has_api_token: true,
      allow_insecure_tls: false,
      notify_on_import: true,
      notify_on_upgrade: true,
      notify_on_rename: true,
      notify_on_delete: true,
      path_mappings: [],
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    },
  ]),
  listNotificationChannels: vi.fn().mockResolvedValue([
    {
      id: '1',
      name: 'Homelab Discord',
      channel_type: 'discord',
      enabled: true,
      allow_insecure_tls: false,
      config: {},
      has_webhook_url: true,
      has_token: false,
      has_user_key: false,
      has_signing_secret: false,
      on_grab: true,
      on_import: true,
      on_upgrade: true,
      on_rename: false,
      on_delete: false,
      on_download_failed: true,
      on_health_issue: true,
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    },
  ]),
  createMediaServer: vi.fn(),
  updateMediaServer: vi.fn(),
  deleteMediaServer: vi.fn(),
  testMediaServer: vi.fn(),
  refreshMediaServer: vi.fn(),
  refreshAllMediaServers: vi.fn(),
  createNotificationChannel: vi.fn(),
  updateNotificationChannel: vi.fn(),
  deleteNotificationChannel: vi.fn(),
  testNotificationChannel: vi.fn(),
  testUnsavedNotificationChannel: vi.fn(),
}));

vi.mock('@/api/libraries', () => ({
  listLibraries: vi.fn().mockResolvedValue([]),
}));

vi.mock('@/api/settings', () => ({
  getGeneralSettings: vi.fn().mockResolvedValue({
    instance_name: 'Marquee',
    public_url: 'https://marquee.lab',
    trusted_proxies: [],
    frame_ancestors: "'self'",
    timezone: 'UTC',
    language: 'en',
    log_level: 'info',
    analytics_enabled: false,
  }),
  putGeneralSettings: vi.fn().mockImplementation((b) => Promise.resolve(b)),
  getAutomationSettings: vi.fn().mockResolvedValue({
    rss_sync_interval_minutes: 15,
    missing_upgrade_sweep_interval_minutes: 60,
    cdh_interval_seconds: 60,
    max_concurrent_downloads: 5,
    auto_search_on_add: true,
    auto_blocklist_on_failure: true,
    bad_groups_enabled: true,
    seadex_enabled: true,
    seadex_best_bonus: 2000,
    seadex_preferred_bonus: 1000,
    cross_seed_webhook_url: null,
    has_cross_seed_api_key: false,
  }),
  putAutomationSettings: vi.fn().mockImplementation((b) => Promise.resolve(b)),
  getMetadataSettings: vi.fn().mockResolvedValue({
    has_tmdb_api_key: true,
    has_tvdb_api_key: false,
    has_tvdb_pin: false,
    language: 'en-US',
    region: 'US',
    prefer_english_titles: true,
    include_adult: false,
    default_episode_ordering: 'tmdb_aired',
    anime_mapping_sync_enabled: true,
  }),
  putMetadataSettings: vi.fn(),
  testTmdb: vi.fn(),
  testTvdb: vi.fn(),
  testTvMaze: vi.fn(),
  syncAnimeMappings: vi.fn(),
  getAuthSettings: vi.fn().mockResolvedValue({
    local_auth_enabled: true,
    session_lifetime_days: 14,
    has_oidc_client_secret: false,
    oidc: { enabled: false },
    plex: { enabled: false },
    jellyfin: { enabled: false },
    forward_auth: { enabled: false },
  }),
  putAuthSettings: vi.fn(),
}));

vi.mock('@/api/iam', () => ({
  listUsers: vi.fn().mockResolvedValue([
    {
      id: 'u1',
      username: 'kevin',
      email: 'kevin@lab.local',
      disabled: false,
      has_local_password: true,
      roles: ['Admin'],
      permissions: ['system.users'],
      identities: [],
      overrides: [],
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    },
  ]),
  listRoles: vi.fn().mockResolvedValue([
    {
      id: 'r1',
      name: 'Admin',
      description: 'Full access',
      is_system: true,
      permissions: ['system.users', 'system.settings'],
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    },
  ]),
  createUser: vi.fn(),
  updateUser: vi.fn(),
  deleteUser: vi.fn(),
  createRole: vi.fn(),
  updateRole: vi.fn(),
  deleteRole: vi.fn(),
}));

vi.mock('@/api/security', () => ({
  listApiKeys: vi.fn().mockResolvedValue([
    {
      id: 'k1',
      name: 'Jellyseerr',
      key_prefix: 'mq_live_ab',
      created_at: '2026-01-01T00:00:00Z',
      last_used_at: null,
    },
  ]),
  createApiKey: vi.fn(),
  deleteApiKey: vi.fn(),
  listSessions: vi.fn().mockResolvedValue([]),
  revokeSession: vi.fn(),
  revokeOtherSessions: vi.fn().mockResolvedValue({ revoked: 0 }),
  listAuditLogs: vi.fn().mockResolvedValue({ items: [], total: 0, page: 1, page_size: 50, has_more: false }),
}));

vi.mock('@/api/system', () => ({
  getSystemStatus: vi.fn().mockResolvedValue({
    version: '2.0.0-alpha.1',
    database_backend: 'sqlite',
    ffprobe_available: true,
    os: 'linux',
    arch: 'x86_64',
    secret_key_source: 'file',
    config_dir: '/config',
    started_at: '2026-01-01T00:00:00Z',
    uptime_seconds: 3600,
  }),
  healthSourceToSettingsRoute: vi.fn().mockReturnValue('/settings/system'),
  backupDownloadUrl: vi.fn((f: string) => `/api/v1/system/backups/${f}/download`),
  restoreBackupUpload: vi.fn(),
  getDiagnostics: vi.fn().mockResolvedValue({
    media_items: 120,
    version_targets: 140,
    media_files: 500,
    active_sessions: 2,
    jobs_queued: 0,
    jobs_running: 0,
    jobs_failed: 0,
    libraries: 3,
    download_clients: 1,
    indexers: 2,
    outbox_pending: 0,
    outbox_dead: 0,
    tracked_downloads: 1,
    database_backend: 'sqlite',
  }),
  getSystemHealth: vi.fn().mockResolvedValue([]),
  getDiskSpace: vi.fn().mockResolvedValue([]),
  listSchedules: vi.fn().mockResolvedValue([]),
  runSchedule: vi.fn(),
  listBackups: vi.fn().mockResolvedValue([]),
  createBackup: vi.fn(),
  restoreBackup: vi.fn(),
  deleteBackup: vi.fn(),
  listLogFiles: vi.fn().mockResolvedValue([]),
  tailLogs: vi.fn().mockResolvedValue({ lines: [], total_matched: 0 }),
}));

describe('Settings Batch B (Integrations, Access & System)', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
  });

  it('renders MediaServersSettingsView', async () => {
    const wrapper = mount(MediaServersSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('Living Room Plex');
  });

  it('renders NotificationsSettingsView', async () => {
    const wrapper = mount(NotificationsSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('Homelab Discord');
  });

  it('renders IntegrationsSettingsView with *arr v3 endpoints', async () => {
    const router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/', component: IntegrationsSettingsView },
        { path: '/settings/:pathMatch(.*)*', component: { template: '<div />' } },
      ],
    });
    await router.push('/');
    await router.isReady();
    const wrapper = mount(IntegrationsSettingsView, { global: { plugins: [i18n, router] } });
    await flushPromises();
    expect(wrapper.text()).toContain('https://marquee.lab/radarr');
    expect(wrapper.text()).toContain('https://marquee.lab/sonarr');
  });

  it('renders MetadataSettingsView', async () => {
    const wrapper = mount(MetadataSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('(Configured)');
  });

  it('renders AuthSettingsView', async () => {
    const wrapper = mount(AuthSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('OIDC / SSO');
  });

  it('renders IamSettingsView users and roles', async () => {
    const wrapper = mount(IamSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('kevin');
    expect(wrapper.text()).toContain('Admin');
  });

  it('renders SecuritySettingsView API keys', async () => {
    const wrapper = mount(SecuritySettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('Jellyseerr');
    expect(wrapper.text()).toContain('mq_live_ab');
  });

  it('renders SystemSettingsView runtime status and diagnostics', async () => {
    const wrapper = mount(SystemSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('2.0.0-alpha.1');
    expect(wrapper.text()).toContain('No health issues detected.');
  });
});
