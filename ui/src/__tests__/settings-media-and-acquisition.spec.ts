import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { i18n } from '@/i18n';

vi.mock('vue-router', async (importOriginal) => {
  const actual = await importOriginal<typeof import('vue-router')>();
  return {
    ...actual,
    useRouter: () => ({ push: vi.fn(), replace: vi.fn() }),
    useRoute: () => ({ path: '/settings', query: {}, params: {} }),
  };
});
import GeneralSettingsView from '@/views/settings/GeneralSettingsView.vue';
import LibrariesSettingsView from '@/views/settings/LibrariesSettingsView.vue';
import MediaManagementSettingsView from '@/views/settings/MediaManagementSettingsView.vue';
import QualitySettingsView from '@/views/settings/QualitySettingsView.vue';
import IndexersSettingsView from '@/views/settings/IndexersSettingsView.vue';
import DownloadsSettingsView from '@/views/settings/DownloadsSettingsView.vue';

vi.mock('@/api/settings', () => ({
  getGeneralSettings: vi.fn().mockResolvedValue({
    instance_name: 'Marquee Lab',
    public_url: 'https://marquee.example.com',
    trusted_proxies: [],
    frame_ancestors: "'self'",
    timezone: 'America/New_York',
    language: 'en',
    log_level: 'info',
    analytics_enabled: false,
  }),
  putGeneralSettings: vi.fn().mockImplementation((b) => Promise.resolve(b)),
  getProxyDiagnostics: vi.fn().mockResolvedValue({
    observed_peer_ip: '127.0.0.1',
    effective_client_ip: '127.0.0.1',
    effective_origin: 'https://marquee.example.com',
    is_https: true,
    matched_trusted_proxy: true,
    active_trusted_proxies: [],
    active_base_path: '',
    active_frame_ancestors: "'self'",
    observed_headers: { host: 'marquee.example.com', x_forwarded_for: null, x_forwarded_proto: null, x_forwarded_host: null, cf_connecting_ip: null },
    detected_forward_auth_headers: {},
    oidc_callback_url: 'https://marquee.example.com/auth/oidc/callback',
    plex_callback_url: 'https://marquee.example.com/login',
    suggestions: [],
  }),
  getAutomationSettings: vi.fn().mockResolvedValue({
    rss_sync_interval_minutes: 15,
    missing_upgrade_sweep_interval_minutes: 60,
    cdh_interval_seconds: 30,
    max_concurrent_downloads: 5,
    auto_search_on_add: true,
    auto_blocklist_on_failure: true,
    bad_groups_enabled: true,
    seadex_enabled: true,
    seadex_best_bonus: 3000,
    seadex_preferred_bonus: 1500,
  }),
  putAutomationSettings: vi.fn().mockImplementation((b) => Promise.resolve(b)),
}));

vi.mock('@/api/libraries', () => ({
  listLibraries: vi.fn().mockResolvedValue([
    {
      id: '1',
      name: 'Movies 4K',
      media_type: 'movie',
      enabled: true,
      root_folders: [{ id: '10', library_id: '1', path: '/media/movies', is_default: true, created_at: '2026-01-01T00:00:00Z' }],
      default_tags: [],
      default_monitor_preset: 'all',
      default_minimum_availability: 'released',
      default_use_season_folders: true,
      monitor_on_scan: true,
      scan_quality_profile_mode: 'library_default',
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    },
  ]),
  listVirtualLibraries: vi.fn().mockResolvedValue([]),
  createLibrary: vi.fn(),
  updateLibrary: vi.fn(),
  deleteLibrary: vi.fn(),
  addRootFolder: vi.fn(),
  removeRootFolder: vi.fn(),
  scanLibrary: vi.fn().mockResolvedValue({ job_id: '1' }),
  createVirtualLibrary: vi.fn(),
  updateVirtualLibrary: vi.fn(),
  deleteVirtualLibrary: vi.fn(),
}));

vi.mock('@/api/tags', () => ({
  listTags: vi.fn().mockResolvedValue([{ id: '1', name: 'uhd', libraries: 1, total_usages: 3, created_at: '2026-01-01T00:00:00Z' }]),
  createTag: vi.fn(),
  deleteTag: vi.fn(),
}));

vi.mock('@/api/mediaManagement', () => ({
  getMediaManagementConfig: vi.fn().mockResolvedValue({
    rename_movies: true,
    rename_episodes: true,
    replace_illegal_characters: true,
    colon_replacement: 'smart',
    multi_episode_style: 'prefixed_range',
    movie_file_format: '{Movie Title} ({Release Year})',
    movie_folder_format: '{Movie Title} ({Release Year})',
    standard_episode_format: '{Series Title} - S{Season:00}E{Episode:00}',
    anime_episode_format: '{Series Title} - {Absolute:000}',
    daily_episode_format: '{Series Title} - {Air-Date}',
    series_folder_format: '{Series Title}',
    season_folder_format: 'Season {Season:00}',
    specials_folder_format: 'Specials',
    read_only_mode: false,
    recycle_bin_path: '/media/.recycle',
    recycle_bin_cleanup_days: 7,
    minimum_free_space_mb: 100,
    extra_file_extensions: ['srt', 'ass'],
    use_hardlinks: true,
    use_ffprobe: true,
    import_extra_files: true,
    unmonitor_deleted_media: false,
    delete_empty_folders: true,
    create_empty_folders: false,
    set_permissions: false,
    chmod_file: '644',
    chmod_folder: '755',
  }),
  putMediaManagementConfig: vi.fn().mockImplementation((b) => Promise.resolve(b)),
  getHygienePolicy: vi.fn().mockResolvedValue({ block_no_video_torrents: true, blocked_extensions: ['.exe'] }),
  putHygienePolicy: vi.fn().mockImplementation((b) => Promise.resolve(b)),
  listImportExclusions: vi.fn().mockResolvedValue({ items: [], total: 0, page: 1, page_size: 100, has_more: false }),
  previewNaming: vi.fn(),
  cleanupRecycleBin: vi.fn(),
  removeImportExclusion: vi.fn(),
}));

vi.mock('@/api/quality', () => ({
  listQualityProfiles: vi.fn().mockResolvedValue([
    {
      id: '1',
      name: 'UHD Bluray + WEB',
      media_type: 'movie',
      mode: 'advanced',
      cutoff_quality: 'Bluray-2160p',
      upgrade_allowed: true,
      min_format_score: 0,
      cutoff_format_score: 10000,
      min_upgrade_increment: 1,
      qualities: [],
      format_scores: {},
      source: 'user',
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    },
  ]),
  listCustomFormats: vi.fn().mockResolvedValue([]),
  listQualityDefinitions: vi.fn().mockResolvedValue([
    {
      id: '1',
      quality_name: 'Bluray-1080p',
      title: '1080p Blu-ray',
      min_mb_per_min: 30,
      max_mb_per_min: 200,
      preferred_mb_per_min: 100,
    },
  ]),
  listAnimePresets: vi.fn().mockResolvedValue([]),
  getBadGroupsFeed: vi.fn().mockResolvedValue({
    source: 'trash',
    groups: ['YTS', 'MeGusta'],
    custom_url: null,
    last_synced_at: null,
    last_error: null,
  }),
  updateBadGroupsFeed: vi.fn(),
  refreshBadGroupsFeed: vi.fn(),
  simulateQualityProfile: vi.fn().mockResolvedValue({
    summary: {
      narrative: 'Grabs 4K Blu-ray and upgrades automatically.',
      will_download: ['4K Blu-ray'],
      will_block: ['CAM / Workprint'],
      upgrade_story: 'Upgrades up to 4K Blu-ray.',
    },
    best_pick: null,
    releases: [],
    effective_cutoff_format_score: 0,
  }),
  updateQualityDefinition: vi.fn(),
  listQualityTiers: vi.fn().mockResolvedValue([]),
  listSyncSources: vi.fn().mockResolvedValue([]),
  listReleaseProfiles: vi.fn().mockResolvedValue([]),
  listDelayProfiles: vi.fn().mockResolvedValue([]),
  createQualityProfile: vi.fn(),
  updateQualityProfile: vi.fn(),
  deleteQualityProfile: vi.fn(),
  createCustomFormat: vi.fn(),
  updateCustomFormat: vi.fn(),
  deleteCustomFormat: vi.fn(),
  applyQualitySizePreset: vi.fn().mockResolvedValue([]),
  createSyncSource: vi.fn(),
  updateSyncSource: vi.fn(),
  deleteSyncSource: vi.fn(),
  runSyncSource: vi.fn(),
  importRawQualityPayload: vi.fn(),
  listQualityCatalog: vi.fn().mockResolvedValue([]),
  importQualityCatalog: vi.fn(),
  evaluateRelease: vi.fn(),
  createReleaseProfile: vi.fn(),
  updateReleaseProfile: vi.fn(),
  deleteReleaseProfile: vi.fn(),
  createDelayProfile: vi.fn(),
  updateDelayProfile: vi.fn(),
  deleteDelayProfile: vi.fn(),
}));

vi.mock('@/api/acquisition', () => ({
  listIndexers: vi.fn().mockResolvedValue([
    {
      id: '1',
      name: 'Prowlarr Torrent',
      protocol: 'torznab',
      base_url: 'http://prowlarr:9696/1/',
      api_path: '/api',
      enabled: true,
      enable_rss: true,
      enable_automatic_search: true,
      enable_interactive_search: true,
      priority: 25,
      minimum_seeders: 1,
      freeleech_mode: 'none',
      allow_insecure_tls: false,
      has_api_key: true,
      categories: [],
      avg_response_ms: 120,
      consecutive_failures: 0,
      rate_limit_per_min: 60,
      created_at: '2026-01-01T00:00:00Z',
    },
  ]),
  listDownloadClients: vi.fn().mockResolvedValue([
    {
      id: '1',
      name: 'qBittorrent Main',
      client_type: 'qbittorrent',
      protocol: 'torrent',
      base_url: 'http://qbittorrent:8080',
      enabled: true,
      has_secret: true,
      priority: 1,
      category_movies: 'movies',
      category_tv: 'tv',
      category_anime: 'anime',
      add_paused: false,
      remove_completed: true,
      remove_failed: true,
      ignore_tls_errors: false,
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    },
  ]),
  listRemotePathMappings: vi.fn().mockResolvedValue([]),
  createIndexer: vi.fn(),
  updateIndexer: vi.fn(),
  deleteIndexer: vi.fn(),
  testIndexer: vi.fn(),
  testIndexerConfig: vi.fn(),
  resetIndexerHealth: vi.fn(),
  getProwlarrConfig: vi.fn().mockResolvedValue({
    base_url: 'http://prowlarr:9696',
    has_api_key: false,
    sync_indexers: true,
    sync_download_clients: false,
    tag_filter: '',
    last_synced_at: null,
  }),
  saveProwlarrConfig: vi.fn(),
  testProwlarr: vi.fn(),
  syncProwlarr: vi.fn(),
  runRssSync: vi.fn(),
  runSearchSweep: vi.fn(),
  createDownloadClient: vi.fn(),
  updateDownloadClient: vi.fn(),
  deleteDownloadClient: vi.fn(),
  testDownloadClient: vi.fn(),
  testDownloadClientConfig: vi.fn(),
  createRemotePathMapping: vi.fn(),
  deleteRemotePathMapping: vi.fn(),
}));

describe('Settings — Media & Acquisition', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
  });

  it('renders GeneralSettingsView with derived OIDC & Arr endpoints', async () => {
    const wrapper = mount(GeneralSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('https://marquee.example.com/auth/oidc/callback');
    expect(wrapper.text()).toContain('https://marquee.example.com/api/v3');
    expect(wrapper.text()).not.toContain('Automation & Scoring');
  });

  it('renders LibrariesSettingsView with libraries and root folders', async () => {
    const wrapper = mount(LibrariesSettingsView, {
      global: { plugins: [i18n], stubs: { RouterLink: { template: '<a><slot /></a>' } } },
    });
    await flushPromises();
    expect(wrapper.text()).toContain('Movies 4K');
    expect(wrapper.text()).toContain('/media/movies');
  });

  it('renders MediaManagementSettingsView naming templates', async () => {
    const wrapper = mount(MediaManagementSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('NAMING TEMPLATES');
  });

  it('renders QualitySettingsView with outcome banner, stances, and live simulator', async () => {
    const wrapper = mount(QualitySettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('UHD Bluray + WEB');
    expect(wrapper.text()).toContain('Grabs 4K Blu-ray and upgrades automatically.');
    expect(wrapper.text()).toContain('LIVE RELEASE SIMULATOR');
  });

  it('renders IndexersSettingsView indexers list and search automation tab', async () => {
    const wrapper = mount(IndexersSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('Prowlarr Torrent');
    expect(wrapper.text()).toContain('Search & Automation');
  });

  it('renders DownloadsSettingsView download clients list and download handling tab', async () => {
    const wrapper = mount(DownloadsSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('qBittorrent Main');
    expect(wrapper.text()).toContain('Download Handling');
  });
});
