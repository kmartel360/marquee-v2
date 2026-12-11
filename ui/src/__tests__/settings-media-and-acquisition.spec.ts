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
  getNamingReference: vi.fn().mockResolvedValue({
    ffprobe_available: true,
    read_only_env_locked: false,
    tokens: [
      { token: '{Movie Title}', category: 'movie', description: 'Movie title', example: 'Dune - Part Two' },
      { token: '{MediaInfo VideoDynamicRangeType}', category: 'media', description: 'HDR/DV format (DV, HDR10, HDR10+)', example: 'DV HDR10' },
      { token: '{Custom Formats}', category: 'media', description: 'Matched Custom Formats marked for renaming', example: 'IMAX Enhanced' },
      { token: '{Absolute:000}', category: 'tv', description: 'Zero-padded anime absolute number', example: '012' },
    ],
    presets: {
      trash: {
        rename_movies: true,
        rename_episodes: true,
        replace_illegal_characters: true,
        colon_replacement: 'smart',
        multi_episode_style: 'prefixed_range',
        movie_folder_format: '{Movie Title} ({Release Year}) {tmdb-{TmdbId}}',
        movie_file_format: '{Movie Title} ({Release Year}) {edition-{Edition}} [{Quality Full}][{MediaInfo VideoDynamicRangeType}]-{Release Group}',
        series_folder_format: '{Series Title} ({Series Year}) {tmdb-{TmdbId}}',
        season_folder_format: 'Season {Season:00}',
        specials_folder_format: 'Specials',
        standard_episode_format: '{Series Title} - S{Season:00}E{Episode:00} - {Episode Title} [{Quality Full}]-{Release Group}',
        daily_episode_format: '{Series Title} - {Air-Date} - {Episode Title} [{Quality Full}]-{Release Group}',
        anime_episode_format: '{Series Title} - S{Season:00}E{Episode:00} - {Absolute:000} - {Episode Title}',
      },
      plex: {
        rename_movies: true,
        rename_episodes: true,
        replace_illegal_characters: true,
        colon_replacement: 'smart',
        multi_episode_style: 'prefixed_range',
        movie_folder_format: '{Movie Title} ({Release Year}) {tmdb-{TmdbId}}',
        movie_file_format: '{Movie Title} ({Release Year}) {edition-{Edition}}',
        series_folder_format: '{Series Title} ({Series Year}) {tmdb-{TmdbId}}',
        season_folder_format: 'Season {Season:00}',
        specials_folder_format: 'Specials',
        standard_episode_format: '{Series Title} - S{Season:00}E{Episode:00} - {Episode Title}',
        daily_episode_format: '{Series Title} - {Air-Date} - {Episode Title}',
        anime_episode_format: '{Series Title} - S{Season:00}E{Episode:00} - {Absolute:000} - {Episode Title}',
      },
      jellyfin: {
        rename_movies: true,
        rename_episodes: true,
        replace_illegal_characters: true,
        colon_replacement: 'smart',
        multi_episode_style: 'prefixed_range',
        movie_folder_format: '{Movie Title} ({Release Year}) [tmdbid-{TmdbId}]',
        movie_file_format: '{Movie Title} ({Release Year}) [{Quality Full}][{MediaInfo VideoCodec}]',
        series_folder_format: '{Series Title} ({Series Year}) [tmdbid-{TmdbId}]',
        season_folder_format: 'Season {Season:00}',
        specials_folder_format: 'Season 00',
        standard_episode_format: '{Series Title} S{Season:00}E{Episode:00} {Episode Title} [{Quality Full}]',
        daily_episode_format: '{Series Title} {Air-Date} {Episode Title}',
        anime_episode_format: '{Series Title} S{Season:00}E{Episode:00} - {Absolute:000} {Episode Title}',
      },
    },
  }),
  previewNaming: vi.fn().mockResolvedValue({
    movie_folder: 'Dune - Part Two (2024) {tmdb-693134}',
    movie_file: 'Dune - Part Two (2024).mkv',
    series_folder: 'Breaking Bad (2008)',
    season_folder: 'Season 01',
    specials_folder: 'Specials',
    standard_episode: 'Breaking Bad - S01E05 - Ozymandias.mkv',
    multi_episode: 'Breaking Bad - S01E01-E03 - Pilot.mkv',
    daily_episode: 'The Daily Show - 2024-05-01 - Episode.mkv',
    anime_episode: 'Frieren - S01E12 - 012 - A Real Hero.mkv',
  }),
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

  it('renders MediaManagementSettingsView naming templates, presets, and expandable all-tokens reference', async () => {
    const wrapper = mount(MediaManagementSettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('NAMING TEMPLATES');
    expect(wrapper.text()).toContain('TRaSH Recommended');
    expect(wrapper.text()).toContain('Plex Standard');
    expect(wrapper.text()).toContain('Jellyfin / Emby');
    expect(wrapper.text()).toContain('Specials Folder Format');
    expect(wrapper.text()).toContain('Daily Episode Format');
    expect(wrapper.text()).toContain('Show All Tokens (4)');
    expect(wrapper.text()).not.toContain('Matched Custom Formats marked for renaming');

    // Expand all tokens drawer
    const toggleBtn = wrapper.findAll('button').find((b) => b.text().includes('Show All Tokens'));
    expect(toggleBtn).toBeDefined();
    await toggleBtn!.trigger('click');
    expect(wrapper.text()).toContain('Matched Custom Formats marked for renaming');

    // Click a token to insert it into active field (default: movie_file_format)
    const cfBtn = wrapper.findAll('button').find((b) => b.text().includes('{Custom Formats}'));
    expect(cfBtn).toBeDefined();
    await cfBtn!.trigger('click');
    const movieFileInput = wrapper
      .findAll('label')
      .find((l) => l.text().includes('Movie File Format'))!
      .find('input');
    expect((movieFileInput.element as HTMLInputElement).value).toContain('{Custom Formats}');

    // Apply Jellyfin preset and verify folder format updates
    const jellyfinBtn = wrapper.findAll('button').find((b) => b.text().includes('Jellyfin / Emby'));
    expect(jellyfinBtn).toBeDefined();
    await jellyfinBtn!.trigger('click');
    const movieFolderInput = wrapper
      .findAll('label')
      .find((l) => l.text().includes('Movie Folder Format'))!
      .find('input');
    expect((movieFolderInput.element as HTMLInputElement).value).toBe('{Movie Title} ({Release Year}) [tmdbid-{TmdbId}]');

    // Switch to Importing & Safety tab and verify v1 file handling features
    const importingTab = wrapper.findAll('button').find((b) => b.text().includes('Importing & Safety'));
    expect(importingTab).toBeDefined();
    await importingTab!.trigger('click');
    expect(wrapper.text()).toContain('FILE HANDLING, HARDLINKS & IMPORT SAFETY');
    expect(wrapper.text()).toContain('Installed');
    expect(wrapper.text()).toContain('Create Empty Media Folders');
    expect(wrapper.text()).toContain('Set Unix Permissions (chmod)');

    // Folder chmod starts disabled until Set Unix Permissions is checked
    const folderChmodInput = wrapper
      .findAll('label')
      .find((l) => l.text().includes('Folder chmod'))!
      .find('input');
    expect((folderChmodInput.element as HTMLInputElement).disabled).toBe(true);
    const setPermsCheckbox = wrapper
      .findAll('label')
      .find((l) => l.text().includes('Set Unix Permissions (chmod)'))!
      .find('input');
    await setPermsCheckbox.setValue(true);
    expect((folderChmodInput.element as HTMLInputElement).disabled).toBe(false);

    // Clearing Recycle Bin path shows the unconfigured warning callout
    const recycleInput = wrapper.find('input[placeholder="/media/.recycle"]');
    await recycleInput.setValue('');
    expect(wrapper.text()).toContain('Recycle Bin is not configured.');
  });

  it('renders QualitySettingsView with outcome banner, stances, and live simulator', async () => {
    const wrapper = mount(QualitySettingsView, { global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.text()).toContain('UHD Bluray + WEB');
    expect(wrapper.text()).toContain('Grabs 4K Blu-ray and upgrades automatically.');
    expect(wrapper.text()).toContain('LIVE RELEASE SIMULATOR');
  });

  it('renders Simple Mode with Step 1 Global Size Strategy, Step 2 lifecycle with approximate file size ranges, and Steps 3-4', async () => {
    const qualityApi = await import('@/api/quality');
    vi.mocked(qualityApi.listQualityProfiles).mockResolvedValueOnce([
      {
        id: '2',
        name: '1080p Movies',
        media_type: 'movie',
        mode: 'simple',
        cutoff_quality: 'Bluray-1080p',
        upgrade_allowed: true,
        min_format_score: 0,
        cutoff_format_score: 0,
        min_upgrade_increment: 1,
        qualities: [
          { name: 'Bluray-1080p', allowed: true },
          { name: 'WEBDL-1080p', allowed: true },
        ],
        format_scores: {},
        simple_config: {
          enabled: true,
          codec: 'any',
          language: 'english_prefer',
          prefer_hdr: true,
          avoid_incompatible: true,
          prefer_surround: false,
          block_junk: true,
          block_known_bad_groups: true,
          avoid_groups: [],
          prefer_groups: [],
          anime_preset: null,
          prefer_seadex: false,
        },
        source: 'user',
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
      },
    ]);
    vi.mocked(qualityApi.applyQualitySizePreset).mockResolvedValueOnce([
      {
        id: '1',
        quality_name: 'Bluray-1080p',
        title: '1080p Blu-ray',
        min_mb_per_min: 15,
        max_mb_per_min: 85,
        preferred_mb_per_min: 50,
      },
    ]);

    const wrapper = mount(QualitySettingsView, { global: { plugins: [i18n] } });
    await flushPromises();

    expect(wrapper.text()).toContain('STEP 1');
    expect(wrapper.text()).toContain('GLOBAL SIZE STRATEGY');
    expect(wrapper.text()).toContain('STEP 2');
    expect(wrapper.text()).toContain('MOVIE QUALITY LIFECYCLE');
    expect(wrapper.text()).toContain('STEP 3');
    expect(wrapper.text()).toContain('STEP 4');
    // 30 MB/min * 120m = 3.5 GB, 200 MB/min * 120m = 23.4 GB
    expect(wrapper.text()).toContain('≈ 3.5 GB – 23.4 GB');

    const compactBtn = wrapper.findAll('button').find((b) => b.text().includes('Compact'));
    expect(compactBtn).toBeDefined();
    await compactBtn!.trigger('click');
    await flushPromises();

    expect(qualityApi.applyQualitySizePreset).toHaveBeenCalledWith('compact');
    // 15 MB/min * 120m = 1.8 GB, 85 MB/min * 120m = 10.0 GB
    expect(wrapper.text()).toContain('≈ 1.8 GB – 10.0 GB');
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
